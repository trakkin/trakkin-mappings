use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
    sync::Arc,
};

use anyhow::Result;
use serde::Serialize;
use sqlx::PgPool;
use tokio_util::sync::CancellationToken;
use trakkin_mappings_corpus::{Edit, Snapshot};
use trakkin_mappings_language::{Digest, domain_digest};

use crate::{
    Progress,
    audit::{Audit, Score, meaning},
    discover::Found,
    history, install,
    patch::Update,
    report::Report,
    run::find,
};

/// What a run would do now.
#[derive(Serialize)]
pub struct Preview {
    #[serde(flatten)]
    pub report: Report,
    pub audit: Audited,
    pub sample: Sample,
}

/// How the published mappings and the new ones do against the judged ones.
#[derive(Serialize)]
pub struct Audited {
    pub published: Score,
    pub found: Score,
}

/// Random mappings for a person to judge. The same data gives the same ones.
#[derive(Serialize)]
pub struct Sample {
    pub found: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub suggested: Vec<String>,
}

/// Shows what a run would do without saving anything.
pub async fn preview(
    pool: &PgPool,
    url: &str,
    snapshot: Arc<Snapshot>,
    audit: &Audit,
    size: usize,
    connections: NonZeroUsize,
    progress: impl Fn(Progress) + Send + Sync + 'static,
) -> Result<Preview> {
    install(pool).await?;
    let mut conn = pool.acquire().await?;
    let previous = history::previous(&mut conn).await?;
    let progress = Arc::new(progress);
    let cancel = CancellationToken::new();
    let found = find(
        pool,
        &mut conn,
        url,
        &snapshot,
        connections,
        cancel,
        progress,
    );
    let (catalog, discovery) = found.await?;
    let update = Update::new(&snapshot, &catalog, &discovery);
    let judged = audit.roots();
    let published = judged
        .iter()
        .flat_map(|root| snapshot.by_reference(root, None, usize::MAX))
        .collect::<BTreeMap<_, _>>();
    let published = published.values().map(|assertion| assertion.evaluated());
    let about = |found: &&Found| {
        let mut entries = found.entries.iter();
        entries.any(|entry| judged.contains(&catalog.get(*entry).reference))
    };
    let found = discovery.mappings.iter().filter(about);
    let found = found
        .map(|found| meaning(&found.text))
        .collect::<Result<Vec<_>>>()?;
    let removed = update.patch.edits.iter().filter_map(|edit| match edit {
        Edit::Remove { id, .. } => Some((id, snapshot.get(id)?.record.authored_statement())),
        Edit::Add { .. } | Edit::Replace { .. } => None,
    });
    let run = "preview".to_owned();
    let report = Report::new(run, &snapshot, &discovery, &update, &previous);
    let seed = &report.patch_digest;
    Ok(Preview {
        audit: Audited {
            published: audit.score(published),
            found: audit.score(found.into_iter()),
        },
        sample: Sample {
            found: pick(seed, size, discovery.mappings.iter().map(text)),
            added: pick(seed, size, update.added.iter().copied().map(text)),
            removed: pick(seed, size, removed),
            suggested: pick(seed, size, discovery.suggestions.iter().map(text)),
        },
        report,
    })
}

fn text(found: &Found) -> (&Digest, String) {
    (&found.id, found.text.clone())
}

fn pick<'a>(
    seed: &Digest,
    size: usize,
    all: impl Iterator<Item = (&'a Digest, String)>,
) -> Vec<String> {
    let mut picked = BTreeSet::new();
    for (id, text) in all {
        let order = domain_digest("trakkin:sample:v1", format!("{seed}{id}").as_bytes());
        picked.insert((order, text));
        if picked.len() > size {
            picked.pop_last();
        }
    }
    picked.into_iter().map(|(_, text)| text).collect()
}
