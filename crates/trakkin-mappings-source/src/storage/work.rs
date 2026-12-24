use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Row, types::Json};

use super::{PostgresStore, postgres::SAVE_STATE, session::Transaction};
use crate::{Acquired, AcquisitionIntent, TaskDescriptor, VerificationKind, WorkRequest};

const REQUEST_VERIFICATION: &str = "INSERT INTO ingestion.verification(source,scope,requested,reason,hints,domains)
             VALUES($1,$2,nextval('ingestion.acquisition_generation'),$3,jsonb_build_array($3::text),$4)
             ON CONFLICT(source,scope) DO UPDATE SET requested=nextval('ingestion.acquisition_generation'),
                reason=EXCLUDED.reason,domains=EXCLUDED.domains,
                hints=(SELECT jsonb_agg(value ORDER BY position) FROM
                    jsonb_array_elements(ingestion.verification.hints || EXCLUDED.hints)
                    WITH ORDINALITY values(value,position)
                    WHERE position>GREATEST(0,jsonb_array_length(ingestion.verification.hints)-1023))
             WHERE NOT ingestion.verification.hints ? $3";

const SAVE_PARENT_HINTS: &str =
    "INSERT INTO ingestion.acquisition_parent_hints AS current(source,key,parent)
             SELECT $1,key,parent FROM jsonb_to_recordset($2) incoming(key text,parent text)
             ON CONFLICT(source,key) DO UPDATE SET parent=EXCLUDED.parent
             WHERE current.parent IS DISTINCT FROM EXCLUDED.parent";

#[derive(Default)]
pub(crate) struct AcquisitionContext {
    pub metadata: Value,
    pub parent_hint: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Task {
    pub root: String,
    pub generation: i64,
    pub key: String,
    pub descriptor: TaskDescriptor,
}

pub struct TaskCompletion {
    pub task: Task,
    pub acquired: Acquired,
}

#[derive(Debug, PartialEq)]
pub(crate) struct ReadyRoot {
    pub key: String,
    pub generation: i64,
    pub verification: Option<VerificationKind>,
}

pub struct RootCompletion {
    pub root: String,
    pub generation: i64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Verification {
    pub requested: i64,
    pub completed: i64,
    pub cursor: Option<String>,
    pub boundary: Option<i64>,
    pub reason: Option<String>,
    pub last_completed_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct QueuedRequirement {
    token: String,
    descriptor: TaskDescriptor,
    verification: i64,
}

struct Outstanding {
    current: QueuedRequirement,
    next: Option<QueuedRequirement>,
    pending: bool,
    frozen: bool,
}

fn parent_hint_document(hints: &[(String, String)]) -> Result<Value> {
    let mut incoming = BTreeMap::new();
    for (key, parent) in hints {
        ensure!(
            !key.is_empty() && !parent.is_empty(),
            "Empty acquisition parent hint"
        );
        incoming.insert(key, parent);
    }
    Ok(Value::Array(
        incoming
            .into_iter()
            .map(|(key, parent)| json!({"key":key,"parent":parent}))
            .collect(),
    ))
}

fn queue_requirements(
    transaction: &mut Transaction<'_>,
    source: &str,
    scope: &str,
    updates: &[Value],
    roots: &[String],
) -> Result<()> {
    let capture = "WITH incoming AS (
            SELECT root, requirement, preserve, requirement->>'token' token,
                   requirement->'descriptor' descriptor, (requirement->>'verification')::bigint required_verification
            FROM json_to_recordset($3::text::json) input(root text,requirement json,preserve boolean)
         ), updated AS (
            UPDATE ingestion.acquisitions work SET
                next_requirement=CASE WHEN incoming.preserve THEN incoming.requirement ELSE NULL END,
                generation=CASE WHEN incoming.preserve THEN work.generation
                    ELSE nextval('ingestion.acquisition_generation') END,
                token=CASE WHEN incoming.preserve THEN work.token ELSE incoming.token END,
                descriptor=CASE WHEN incoming.preserve THEN work.descriptor ELSE incoming.descriptor END,
                required_verification=CASE WHEN incoming.preserve THEN work.required_verification
                    ELSE incoming.required_verification END,
                unfinished=CASE WHEN incoming.preserve THEN work.unfinished ELSE 1 END,
                scheduled_at=CASE WHEN work.pending THEN work.scheduled_at ELSE clock_timestamp() END,
                pending=true
            FROM incoming WHERE work.source=$1 AND work.scope=$2 AND work.root=incoming.root
         )
         INSERT INTO ingestion.acquisitions(source,scope,root,token,descriptor,required_verification)
         SELECT $1,$2,root,token,descriptor,required_verification FROM incoming
         WHERE NOT EXISTS (SELECT 1 FROM ingestion.acquisitions work
            WHERE work.source=$1 AND work.scope=$2 AND work.root=incoming.root)";
    let discard = "DELETE FROM ingestion.acquisition_tasks task USING ingestion.acquisitions work
         WHERE task.source=$1 AND task.scope=$2 AND task.root=ANY($3)
            AND work.source=task.source AND work.scope=task.scope AND work.root=task.root
            AND work.generation<>task.generation";
    let initialize =
        "INSERT INTO ingestion.acquisition_tasks(source,scope,root,generation,key,descriptor)
         SELECT source,scope,root,generation,root,descriptor::jsonb
         FROM ingestion.acquisitions work WHERE source=$1 AND scope=$2 AND root=ANY($3)
            AND pending AND NOT EXISTS(SELECT 1 FROM ingestion.acquisition_tasks task
                WHERE task.source=work.source AND task.scope=work.scope AND task.root=work.root)";
    transaction.execute(
        capture,
        &[&source, &scope, &serde_json::to_string(updates)?],
    )?;
    transaction.execute(discard, &[&source, &scope, &roots])?;
    transaction.execute(initialize, &[&source, &scope, &roots])?;
    Ok(())
}

impl QueuedRequirement {
    fn merged(mut self, next: Self) -> Self {
        self.token = next.token;
        self.verification = self.verification.max(next.verification);
        self.descriptor.merge_pending(&next.descriptor);
        self
    }
}

impl Outstanding {
    fn plan(self, incoming: QueuedRequirement) -> Option<(QueuedRequirement, bool)> {
        if !self.pending {
            let covered = incoming.descriptor.trigger.parent_refresh
                && self.current.token == incoming.token
                && self.current.verification >= incoming.verification
                && self.current.descriptor.covers(&incoming.descriptor);
            return (!covered && self.current != incoming).then_some((incoming, false));
        }
        let mut incoming = incoming;
        let conflict = self
            .current
            .descriptor
            .conflicting_observation(&incoming.descriptor);
        let merged = self.current.clone().merged(incoming.clone());
        if self.current == incoming || (!conflict && merged == self.current) {
            return None;
        }
        if self.frozen {
            if conflict
                || self
                    .current
                    .descriptor
                    .observation_order(&incoming.descriptor)
                    == Some(Ordering::Greater)
            {
                incoming.descriptor.require_current_observation();
            }
            return match self.next {
                Some(next) => {
                    let merged = next.clone().merged(incoming);
                    (merged != next).then_some((merged, true))
                }
                None => Some((incoming, true)),
            };
        }
        (merged != self.current).then_some((merged, false))
    }
}

impl PostgresStore {
    pub fn capture(
        &mut self,
        state: &impl Serialize,
        token: &str,
        work: &[WorkRequest],
    ) -> Result<()> {
        self.capture_page(state, token, work, &[], &[], &[])
    }

    pub(crate) fn capture_page(
        &mut self,
        state: &impl Serialize,
        token: &str,
        work: &[WorkRequest],
        repairs: &[String],
        domains: &[&str],
        parent_hints: &[(String, String)],
    ) -> Result<()> {
        ensure!(
            self.locked,
            "Acquire the source writer lock before capturing work"
        );
        let verification_statement =
            "SELECT requested,CASE WHEN requested>completed THEN domains ELSE '{}'::text[] END
             FROM ingestion.verification WHERE source=$1 AND scope=$2";
        let checkpoint = SAVE_STATE;
        let mut transaction = self.client.transaction()?;
        for hint in repairs {
            transaction.execute(
                REQUEST_VERIFICATION,
                &[&self.source, &self.scope, &hint, &domains],
            )?;
        }
        if !parent_hints.is_empty() {
            transaction.execute(
                SAVE_PARENT_HINTS,
                &[&self.source, &parent_hint_document(parent_hints)?],
            )?;
        }
        let (verification, uncertain): (i64, Vec<String>) = transaction
            .query_opt(verification_statement, &[&self.source, &self.scope])?
            .map_or((0, Vec::new()), |row| (row.get(0), row.get(1)));
        let mut incoming = BTreeMap::<String, TaskDescriptor>::new();
        for request in work {
            ensure!(!request.root.is_empty(), "Empty acquisition root");
            let mut descriptor = request.descriptor.clone();
            if request
                .root
                .split_once(':')
                .is_some_and(|(domain, _)| uncertain.iter().any(|kind| kind == domain))
            {
                descriptor.require(AcquisitionIntent::Full);
                descriptor.trigger.verification = Some(VerificationKind::Repair);
            }
            incoming
                .entry(request.root.clone())
                .and_modify(|current| current.merge_pending(&descriptor))
                .or_insert(descriptor);
        }
        if !incoming.is_empty() {
            let keys: Vec<_> = incoming.keys().cloned().collect();
            let mut existing: BTreeMap<String, Outstanding> = transaction
                .query(
                    "SELECT
                         work.root, work.token, work.descriptor, work.required_verification,
                         work.next_requirement, work.pending,
                         work.pending AND EXISTS (
                             SELECT 1 FROM ingestion.acquisition_tasks task
                             WHERE task.source = $1 AND task.scope = $2 AND task.root = work.root
                                 AND task.generation = work.generation AND task.result IS NOT NULL
                         )
                     FROM ingestion.acquisitions work
                     WHERE work.source = $1 AND work.scope = $2 AND work.root = ANY($3)",
                    &[&self.source, &self.scope, &keys],
                )?
                .into_iter()
                .map(|row| {
                    Ok((
                        row.try_get(0)?,
                        Outstanding {
                            current: QueuedRequirement {
                                token: row.try_get(1)?,
                                descriptor: row.try_get::<Json<_>, _>(2)?.0,
                                verification: row.try_get(3)?,
                            },
                            next: row.try_get::<Option<Json<_>>, _>(4)?.map(|json| json.0),
                            pending: row.try_get(5)?,
                            frozen: row.try_get(6)?,
                        },
                    ))
                })
                .collect::<Result<_>>()?;
            let mut updates = Vec::new();
            let mut keys = Vec::new();
            for (root, descriptor) in incoming {
                let incoming = QueuedRequirement {
                    token: token.into(),
                    descriptor,
                    verification,
                };
                let planned = if let Some(old) = existing.remove(&root) {
                    old.plan(incoming)
                } else {
                    Some((incoming, false))
                };
                if let Some((requirement, preserve)) = planned {
                    updates
                        .push(json!({"root":root,"requirement":requirement,"preserve":preserve}));
                    keys.push(root);
                }
            }
            if !keys.is_empty() {
                queue_requirements(&mut transaction, &self.source, &self.scope, &updates, &keys)?;
            }
        }
        transaction.execute(checkpoint, &[&self.source, &self.scope, &Json(state)])?;
        transaction.commit()?;
        Ok(())
    }

    pub fn tasks(&mut self, limit: usize) -> Result<Vec<Task>> {
        self.tasks_for(limit, None)
    }

    pub fn tasks_for(&mut self, limit: usize, root: Option<&str>) -> Result<Vec<Task>> {
        ensure!(
            (1..=1000).contains(&limit),
            "Invalid acquisition task limit"
        );
        let statement = "SELECT work.root,work.generation,task.key,task.descriptor
             FROM ingestion.acquisitions work CROSS JOIN LATERAL (
                SELECT key,descriptor FROM ingestion.acquisition_tasks
                WHERE source=$1 AND scope=$2 AND root=work.root AND generation=work.generation
                    AND result IS NULL AND error IS NULL ORDER BY key LIMIT $3
             ) task WHERE work.source=$1 AND work.scope=$2 AND work.pending AND work.unfinished>0
                AND ($4::text IS NULL OR work.root=$4)
             ORDER BY work.verification_priority,work.scheduled_at,work.root,task.key LIMIT $3";
        self.client
            .query(
                statement,
                &[&self.source, &self.scope, &(limit as i64), &root],
            )?
            .into_iter()
            .map(|row| {
                Ok(Task {
                    root: row.try_get(0)?,
                    generation: row.try_get(1)?,
                    key: row.try_get(2)?,
                    descriptor: row.try_get::<Json<TaskDescriptor>, _>(3)?.0,
                })
            })
            .collect()
    }

    pub fn finish_task(&mut self, task: &Task, acquired: Acquired) -> Result<bool> {
        Ok(self.finish_tasks(&[TaskCompletion {
            task: task.clone(),
            acquired,
        }])? > 0)
    }

    pub fn finish_tasks(&mut self, completed: &[TaskCompletion]) -> Result<u64> {
        ensure!(
            self.locked,
            "Acquire the source writer lock before completing work"
        );
        if completed.is_empty() {
            return Ok(0);
        }
        let mut incoming = BTreeMap::new();
        for TaskCompletion { task, acquired } in completed {
            let identity = (task.root.as_str(), task.generation, task.key.as_str());
            if let Some(previous) = incoming.insert(identity, acquired) {
                ensure!(previous == acquired, "Conflicting acquisition task result");
            }
        }
        let document = Value::Array(
            incoming
                .iter()
                .map(|((root, generation, key), result)| {
                    Ok(json!({"root":root,"generation":generation,"key":key,"result":serde_json::to_string(result)?}))
                })
                .collect::<Result<_>>()?,
        );
        let finish = "WITH incoming AS (
                SELECT * FROM jsonb_to_recordset($3) input(root text,generation bigint,key text,result text)
             ), finished AS (
                UPDATE ingestion.acquisition_tasks task SET result=incoming.result,error=NULL
                FROM incoming JOIN ingestion.acquisitions work ON work.source=$1 AND work.scope=$2
                    AND work.root=incoming.root AND work.generation=incoming.generation AND work.pending
                WHERE task.source=$1 AND task.scope=$2 AND task.root=incoming.root
                    AND task.generation=incoming.generation AND task.key=incoming.key AND task.result IS NULL
                RETURNING task.root,task.generation,task.key
             ), progress AS (
                UPDATE ingestion.acquisitions work SET unfinished=work.unfinished-finished.count
                FROM (SELECT root,generation,count(*)::integer count FROM finished GROUP BY root,generation) finished
                WHERE work.source=$1 AND work.scope=$2 AND work.root=finished.root AND work.generation=finished.generation
             ) SELECT root,generation,key FROM finished";
        let has_followups = incoming.values().any(|acquired| !acquired.tasks.is_empty());
        let followup_statements = if has_followups {
            Some(("SELECT incoming.root,incoming.key FROM jsonb_to_recordset($3)
                    incoming(root text,generation bigint,key text,descriptor jsonb)
                 JOIN ingestion.acquisition_tasks task ON task.source=$1 AND task.scope=$2
                    AND task.root=incoming.root AND task.generation=incoming.generation AND task.key=incoming.key
                 WHERE task.descriptor<>incoming.descriptor LIMIT 1", "WITH inserted AS (
                    INSERT INTO ingestion.acquisition_tasks(source,scope,root,generation,key,descriptor)
                    SELECT $1,$2,root,generation,key,descriptor FROM jsonb_to_recordset($3)
                        incoming(root text,generation bigint,key text,descriptor jsonb)
                    ON CONFLICT(source,scope,root,key) DO NOTHING RETURNING root,generation
                 ) UPDATE ingestion.acquisitions work SET unfinished=work.unfinished+inserted.count
                   FROM (SELECT root,generation,count(*)::integer count FROM inserted GROUP BY root,generation) inserted
                   WHERE work.source=$1 AND work.scope=$2 AND work.root=inserted.root AND work.generation=inserted.generation"))
        } else {
            None
        };
        let mut transaction = self.client.transaction()?;
        let finished = transaction
            .query(finish, &[&self.source, &self.scope, &document])
            .context("Persist ingestion acquisition task results")?;
        let accepted: BTreeSet<_> = finished
            .iter()
            .map(|row| {
                (
                    row.get::<String, _>(0),
                    row.get::<i64, _>(1),
                    row.get::<String, _>(2),
                )
            })
            .collect();
        if let Some((conflicts, insert)) = followup_statements {
            let mut followups = BTreeMap::new();
            for ((root, generation, key), acquired) in incoming {
                if !accepted.contains(&(root.to_owned(), generation, key.to_owned())) {
                    continue;
                }
                for crate::TaskRequest { key, descriptor } in &acquired.tasks {
                    ensure!(!key.is_empty(), "Empty acquisition task key");
                    if let Some(previous) = followups.insert((root, generation, key), descriptor) {
                        ensure!(
                            previous == descriptor,
                            "Conflicting acquisition task {key} in {root}"
                        );
                    }
                }
            }
            if !followups.is_empty() {
                let document = Value::Array(followups.into_iter().map(|((root,generation,key),descriptor)|
                    json!({"root":root,"generation":generation,"key":key,"descriptor":descriptor})).collect());
                let conflict =
                    transaction.query_opt(conflicts, &[&self.source, &self.scope, &document])?;
                if let Some(conflict) = conflict {
                    anyhow::bail!(
                        "Conflicting acquisition task {} in {}",
                        conflict.get::<String, _>(1),
                        conflict.get::<String, _>(0)
                    );
                }
                transaction.execute(insert, &[&self.source, &self.scope, &document])?;
            }
        }
        transaction.commit()?;
        Ok(accepted.len() as u64)
    }

    pub fn pending_work(&mut self) -> Result<u64> {
        let statement =
            "SELECT count(*) FROM ingestion.acquisitions WHERE source=$1 AND scope=$2 AND pending";
        Ok(self
            .client
            .query_one(statement, &[&self.source, &self.scope])?
            .get::<i64, _>(0) as u64)
    }

    pub(crate) fn failed_roots(&mut self) -> Result<BTreeMap<String, String>> {
        let statement = "SELECT DISTINCT ON (root) root,error FROM ingestion.acquisition_tasks
             WHERE source=$1 AND scope=$2 AND error IS NOT NULL ORDER BY root,key";
        Ok(self
            .client
            .query(statement, &[&self.source, &self.scope])?
            .into_iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect())
    }

    pub fn retry_errors(&mut self) -> Result<()> {
        let statement = "UPDATE ingestion.acquisition_tasks SET error=NULL WHERE source=$1 AND scope=$2 AND error IS NOT NULL";
        self.client
            .execute(statement, &[&self.source, &self.scope])?;
        Ok(())
    }

    pub fn root_states(&mut self, roots: &[String]) -> Result<BTreeMap<String, (bool, String)>> {
        ensure!(roots.len() <= 1000, "Acquisition lookup exceeds 1000 roots");
        if roots.is_empty() {
            return Ok(BTreeMap::new());
        }
        let statement = "SELECT root,pending,token FROM ingestion.acquisitions
             WHERE source=$1 AND scope=$2 AND root=ANY($3)";
        Ok(self
            .client
            .query(statement, &[&self.source, &self.scope, &roots])?
            .into_iter()
            .map(|row| (row.get(0), (row.get(1), row.get(2))))
            .collect())
    }

    pub fn scope_progress(&mut self, scope: &str) -> Result<(u64, Verification, Vec<String>)> {
        let pending = self.client.query_one("SELECT count(*) FROM ingestion.acquisitions WHERE source=$1 AND scope=$2 AND pending", &[&self.source,&scope])?.get::<i64, _>(0) as u64;
        let errors = self.client.query("SELECT root || ': ' || error FROM ingestion.acquisition_tasks WHERE source=$1 AND scope=$2 AND error IS NOT NULL ORDER BY root,key LIMIT 32", &[&self.source,&scope])?.into_iter().map(|row|row.get(0)).collect();
        let verification = self.client.query_opt("SELECT requested,completed,cursor,boundary,reason,last_completed_at FROM ingestion.verification WHERE source=$1 AND scope=$2", &[&self.source,&scope])?.map(|row| Verification {
            requested:row.get(0),completed:row.get(1),cursor:row.get::<Option<Value>, _>(2).and_then(|value| value.as_str().map(str::to_owned)),boundary:row.get(3),reason:row.get(4),last_completed_at:row.get(5),
        }).unwrap_or_default();
        Ok((pending, verification, errors))
    }

    pub(crate) fn ready_roots(&mut self) -> Result<Vec<ReadyRoot>> {
        let statement = "SELECT root,generation,descriptor->'trigger'->'verification'
             FROM ingestion.acquisitions WHERE source=$1 AND scope=$2 AND pending AND unfinished=0
             ORDER BY scheduled_at,root LIMIT 64";
        self.client
            .query(statement, &[&self.source, &self.scope])?
            .into_iter()
            .map(|row| {
                Ok(ReadyRoot {
                    key: row.try_get(0)?,
                    generation: row.try_get(1)?,
                    verification: row.try_get::<Option<Json<_>>, _>(2)?.map(|json| json.0),
                })
            })
            .collect()
    }

    pub fn pieces(&mut self, root: &str, generation: i64) -> Result<Vec<crate::Acquired>> {
        let statement = "SELECT result FROM ingestion.acquisition_tasks WHERE source=$1 AND scope=$2 AND root=$3
             AND generation=$4 ORDER BY key";
        self.client
            .query(statement, &[&self.source, &self.scope, &root, &generation])
            .context("Read ingestion acquisition task results")?
            .into_iter()
            .map(|row| {
                serde_json::from_str(&row.get::<String, _>(0))
                    .context("Decode ingestion acquisition task result")
            })
            .collect()
    }

    pub fn complete_root(&mut self, root: &str, generation: i64) -> Result<bool> {
        Ok(self.complete_roots(&[RootCompletion {
            root: root.into(),
            generation,
        }])? > 0)
    }

    pub fn complete_roots(&mut self, roots: &[RootCompletion]) -> Result<u64> {
        ensure!(
            self.locked,
            "Acquire the source writer lock before completing work"
        );
        if roots.is_empty() {
            return Ok(0);
        }
        let mut incoming = BTreeMap::new();
        for RootCompletion { root, generation } in roots {
            if let Some(previous) = incoming.insert(root, *generation) {
                ensure!(
                    previous == *generation,
                    "Conflicting acquisition completion for {root}"
                );
            }
        }
        let document = Value::Array(
            incoming
                .into_iter()
                .map(|(root, generation)| json!({"root":root,"generation":generation}))
                .collect(),
        );
        let complete = "UPDATE ingestion.acquisitions work SET pending=false,
                verification=GREATEST(verification,required_verification)
             FROM jsonb_to_recordset($3) incoming(root text,generation bigint)
             WHERE work.source=$1 AND work.scope=$2 AND work.root=incoming.root
                AND work.generation=incoming.generation AND work.pending AND work.unfinished=0
             RETURNING work.root,work.next_requirement IS NOT NULL";
        let discard =
            "DELETE FROM ingestion.acquisition_tasks WHERE source=$1 AND scope=$2 AND root=ANY($3)";
        let requeue = "WITH scheduled AS (
                UPDATE ingestion.acquisitions SET token=next_requirement->>'token',
                    descriptor=next_requirement->'descriptor',next_requirement=NULL,
                    required_verification=(next_requirement->>'verification')::bigint,
                    pending=true,unfinished=1,generation=nextval('ingestion.acquisition_generation'),
                    scheduled_at=clock_timestamp()
                WHERE source=$1 AND scope=$2 AND root=ANY($3) AND next_requirement IS NOT NULL
                RETURNING source,scope,root,generation,descriptor
             ) INSERT INTO ingestion.acquisition_tasks(source,scope,root,generation,key,descriptor)
               SELECT source,scope,root,generation,root,descriptor::jsonb FROM scheduled";
        let mut transaction = self.client.transaction()?;
        let finished = transaction.query(complete, &[&self.source, &self.scope, &document])?;
        if !finished.is_empty() {
            let keys: Vec<String> = finished.iter().map(|row| row.get(0)).collect();
            transaction.execute(discard, &[&self.source, &self.scope, &keys])?;
            if finished.iter().any(|row| row.get::<bool, _>(1)) {
                transaction.execute(requeue, &[&self.source, &self.scope, &keys])?;
            }
        }
        transaction.commit()?;
        Ok(finished.len() as u64)
    }

    pub fn task_error(&mut self, task: &Task, message: &str) -> Result<()> {
        let statement =
            "UPDATE ingestion.acquisition_tasks SET error=$6 WHERE source=$1 AND scope=$2
             AND root=$3 AND generation=$4 AND key=$5";
        self.client.execute(
            statement,
            &[
                &self.source,
                &self.scope,
                &task.root,
                &task.generation,
                &task.key,
                &message,
            ],
        )?;
        Ok(())
    }

    pub fn restart_root(&mut self, task: &Task, message: &str) -> Result<()> {
        ensure!(
            self.locked,
            "Acquire the source writer lock before restarting work"
        );
        let outstanding = "SELECT token,descriptor,required_verification,next_requirement
             FROM ingestion.acquisitions
             WHERE source=$1 AND scope=$2 AND root=$3 AND generation=$4 AND pending";
        let hold = "UPDATE ingestion.acquisition_tasks SET error=$4
             WHERE source=$1 AND scope=$2 AND root=$3";
        let mut transaction = self.client.transaction()?;
        let Some(row) = transaction.query_opt(
            outstanding,
            &[&self.source, &self.scope, &task.root, &task.generation],
        )?
        else {
            return Ok(());
        };
        let current = QueuedRequirement {
            token: row.try_get(0)?,
            descriptor: row.try_get::<Json<_>, _>(1)?.0,
            verification: row.try_get(2)?,
        };
        let requirement = match row.try_get::<Option<Json<_>>, _>(3)? {
            Some(Json(next)) => current.merged(next),
            None => current,
        };
        queue_requirements(
            &mut transaction,
            &self.source,
            &self.scope,
            &[json!({"root":task.root,"requirement":requirement,"preserve":false})],
            std::slice::from_ref(&task.root),
        )?;
        transaction.execute(hold, &[&self.source, &self.scope, &task.root, &message])?;
        transaction.commit()
    }

    pub fn request_verification(&mut self, hint: &str, domains: &[&str]) -> Result<()> {
        ensure!(
            self.locked,
            "Acquire the source writer lock before requesting verification"
        );
        self.client.execute(
            REQUEST_VERIFICATION,
            &[&self.source, &self.scope, &hint, &domains],
        )?;
        Ok(())
    }

    pub fn verification(&mut self) -> Result<Verification> {
        let statement = "SELECT requested,completed,cursor,boundary,reason,last_completed_at
             FROM ingestion.verification WHERE source=$1 AND scope=$2";
        Ok(self
            .client
            .query_opt(statement, &[&self.source, &self.scope])?
            .map(|row| Verification {
                requested: row.get(0),
                completed: row.get(1),
                cursor: row
                    .get::<Option<Value>, _>(2)
                    .and_then(|value| value.as_str().map(str::to_owned)),
                boundary: row.get(3),
                reason: row.get(4),
                last_completed_at: row.get(5),
            })
            .unwrap_or_default())
    }

    pub fn verification_roots(
        &mut self,
        after: &str,
        domains: &[&str],
        limit: usize,
    ) -> Result<Vec<String>> {
        let statement = "SELECT root FROM (
                SELECT key root FROM ingestion.records WHERE source=$1 AND NOT deleted AND domain=ANY($3)
                UNION SELECT root FROM ingestion.acquisitions WHERE source=$1 AND scope=$2
                    AND domain=ANY($3)
             ) roots WHERE root>$4 ORDER BY root LIMIT $5";
        Ok(self
            .client
            .query(
                statement,
                &[&self.source, &self.scope, &domains, &after, &(limit as i64)],
            )?
            .into_iter()
            .map(|row| row.get(0))
            .collect())
    }

    pub(crate) fn repair_roots(
        &mut self,
        after: &str,
        domains: &[&str],
        boundary: i64,
        limit: usize,
    ) -> Result<Vec<String>> {
        let statement = "SELECT root FROM ingestion.acquisitions
             WHERE source=$1 AND scope=$2 AND domain=ANY($3) AND root>$4 AND verification<$5
             ORDER BY root LIMIT $6";
        Ok(self
            .client
            .query(
                statement,
                &[
                    &self.source,
                    &self.scope,
                    &domains,
                    &after,
                    &boundary,
                    &(limit as i64),
                ],
            )?
            .into_iter()
            .map(|row| row.get(0))
            .collect())
    }

    pub fn seed_verification_roots(&mut self, domains: &[&str]) -> Result<()> {
        ensure!(
            self.locked,
            "Acquire the source writer lock before preparing verification"
        );
        if domains.is_empty() {
            return Ok(());
        }
        let statement = "INSERT INTO ingestion.acquisitions(source,scope,root,token,descriptor,required_verification,pending,unfinished)
             SELECT $1,$2,record.key,'verification:seed','{}',0,false,0
             FROM ingestion.records record WHERE record.source=$1 AND record.domain=ANY($3)
                AND NOT record.deleted AND NOT EXISTS(SELECT 1 FROM ingestion.acquisitions work
                    WHERE work.source=$1 AND work.scope=$2 AND work.domain=ANY($3) AND work.root=record.key)
             ON CONFLICT(source,scope,root) DO NOTHING";
        self.client
            .execute(statement, &[&self.source, &self.scope, &domains])?;
        Ok(())
    }

    pub fn reset_pending(&mut self, state: &impl Serialize) -> Result<()> {
        ensure!(
            self.locked,
            "Acquire the source writer lock before resetting pending work"
        );
        let discard = "DELETE FROM ingestion.acquisitions WHERE source=$1 AND scope=$2 AND pending";
        let verification = "UPDATE ingestion.verification SET cursor=NULL,boundary=NULL WHERE source=$1 AND scope=$2";
        let checkpoint = SAVE_STATE;
        let mut transaction = self.client.transaction()?;
        transaction.execute(discard, &[&self.source, &self.scope])?;
        transaction.execute(verification, &[&self.source, &self.scope])?;
        transaction.execute(checkpoint, &[&self.source, &self.scope, &Json(state)])?;
        transaction.commit()?;
        Ok(())
    }

    pub fn verification_progress(
        &mut self,
        cursor: Option<&str>,
        boundary: i64,
        domains: &[&str],
        now: i64,
    ) -> Result<()> {
        let cursor = cursor.map(|value| json!(value));
        let statement = "INSERT INTO ingestion.verification(source,scope,cursor,boundary,domains,last_completed_at)
             VALUES($1,$2,$3,$4,$5,CASE WHEN $3::jsonb IS NULL THEN $6::bigint ELSE NULL END)
             ON CONFLICT(source,scope) DO UPDATE SET cursor=EXCLUDED.cursor,
                boundary=CASE WHEN EXCLUDED.cursor IS NULL THEN NULL ELSE EXCLUDED.boundary END,
                completed=CASE WHEN EXCLUDED.cursor IS NULL THEN GREATEST(ingestion.verification.completed,$4) ELSE ingestion.verification.completed END,
                domains=EXCLUDED.domains,
                last_completed_at=CASE WHEN EXCLUDED.cursor IS NULL THEN $6 ELSE ingestion.verification.last_completed_at END";
        self.client.execute(
            statement,
            &[
                &self.source,
                &self.scope,
                &cursor,
                &boundary,
                &domains,
                &now,
            ],
        )?;
        Ok(())
    }

    pub fn selected(&self, key: &str) -> bool {
        key.split_once(':')
            .is_some_and(|(domain, _)| self.domains.iter().any(|selected| selected == domain))
    }

    pub fn parent_hints(&mut self, keys: &[String]) -> Result<BTreeMap<String, String>> {
        ensure!(keys.len() <= 1000, "Parent hint lookup exceeds 1000 keys");
        if keys.is_empty() {
            return Ok(BTreeMap::new());
        }
        let statement = "SELECT key,parent FROM ingestion.acquisition_parent_hints WHERE source=$1 AND key=ANY($2)";
        Ok(self
            .client
            .query(statement, &[&self.source, &keys])?
            .into_iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect())
    }

    pub fn remember_parent_hints(&mut self, hints: &[(String, String)]) -> Result<()> {
        ensure!(
            self.locked,
            "Acquire the source writer lock before remembering parent hints"
        );
        if !hints.is_empty() {
            self.client.execute(
                SAVE_PARENT_HINTS,
                &[&self.source, &parent_hint_document(hints)?],
            )?;
        }
        Ok(())
    }

    pub(crate) fn current_run_record(
        &mut self,
        run: &str,
        key: &str,
    ) -> Result<Option<super::Record>> {
        let ready: bool = self.client.query_one(
            "SELECT EXISTS(SELECT 1 FROM ingestion.records WHERE source=$1 AND key=$2 AND NOT deleted AND seen_run=$3)
                AND NOT EXISTS(SELECT 1 FROM ingestion.acquisitions WHERE source=$1 AND scope=$4 AND root=$2 AND pending)",
            &[&self.source, &key, &run, &self.scope],
        )?.try_get(0)?;
        if ready { self.get(key) } else { Ok(None) }
    }

    pub(crate) fn acquisition_contexts(
        &mut self,
        keys: &[String],
    ) -> Result<BTreeMap<String, AcquisitionContext>> {
        ensure!(keys.len() <= 1000, "Acquisition lookup exceeds 1000 keys");
        if keys.is_empty() {
            return Ok(BTreeMap::new());
        }
        let statement = "SELECT keys.key,COALESCE(current.metadata,'{}'::jsonb),hint.parent
             FROM unnest($2::text[]) keys(key)
             LEFT JOIN ingestion.current_records current ON current.source=$1 AND current.key=keys.key
             LEFT JOIN ingestion.acquisition_parent_hints hint ON hint.source=$1 AND hint.key=keys.key
             WHERE current.key IS NOT NULL OR hint.key IS NOT NULL";
        Ok(self
            .client
            .query(statement, &[&self.source, &keys])?
            .into_iter()
            .map(|row| {
                (
                    row.get(0),
                    AcquisitionContext {
                        metadata: row.get(1),
                        parent_hint: row.get(2),
                    },
                )
            })
            .collect())
    }
}
