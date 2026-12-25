use std::{collections::BTreeMap, process::Command};

use anyhow::Result;
use chrono::NaiveDate;
use serde_json::json;
use sqlx::PgPool;
use tokio::runtime::{Builder, Runtime};
use trakkin_mappings_corpus::{Commit, Location, testing::Repository};
use trakkin_mappings_language::Record;
use trakkin_mappings_source::{
    registry::definition,
    storage::{self, Batch, PostgresStore, Update},
    testing::{Database, fixture},
};

use super::*;

const FIRST: &str = "2026-12-21";
const SECOND: &str = "2026-12-23";

fn with_changelog(test: impl AsyncFnOnce(Changelog) -> Result<()>) -> Result<()> {
    let db = Database::start();
    let runtime = runtime()?;
    let changelog = runtime.block_on(open(&db))?;
    runtime.block_on(test(changelog))
}

fn runtime() -> Result<Runtime> {
    Ok(Builder::new_current_thread().enable_all().build()?)
}

async fn open(db: &Database) -> Result<Changelog> {
    let pool = PgPool::connect(db.url.as_str()).await?;
    Changelog::install(&pool).await?;
    Ok(Changelog::new(pool))
}

fn commit(repository: &Repository, date: &str, files: &[(&str, &str)]) -> Result<Commit> {
    for (path, text) in files {
        repository.write(path, text);
    }
    repository.run(&["add", "--all"]);
    let status = Command::new("git")
        .current_dir(repository.root())
        .env("GIT_COMMITTER_DATE", date)
        .args(["commit", "--quiet", "--message", "fixture"])
        .status()?;
    assert!(status.success());
    Ok(repository.run(&["rev-parse", "HEAD"]).trim().parse()?)
}

fn day(date: &str) -> NaiveDate {
    date.parse().unwrap()
}

fn totals(day: &Day) -> Vec<(&str, i64, i64, i64)> {
    day.mappings
        .iter()
        .map(|mappings| {
            (
                mappings.sources.as_str(),
                mappings.added,
                mappings.updated,
                mappings.removed,
            )
        })
        .collect()
}

fn statements<'a>(records: impl Iterator<Item = &'a Record>) -> String {
    records
        .map(Record::authored_statement)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn mapping_changes_are_grouped_by_day_and_linked_titles() -> Result<()> {
    with_changelog(async |changelog| {
        let repository = Repository::example();
        commit(
            &repository,
            "2026-12-21T09:00:00Z",
            &[
                (
                    "mappings/a+b/00/1.trk",
                    "a://1 <=> b://1\n\na://1 :: episode(episode=1..12) <=> b://1 :: episode(episode=1..12)\n\na://2 <=> b://2\n",
                ),
                ("mappings/a+b/00/2.trk", "a://3 <=> b://3\n"),
                ("mappings/a/00/1.trk", "a://1 => a://9\n"),
            ],
        )?;
        commit(
            &repository,
            "2026-12-23T01:00:00Z",
            &[(
                "mappings/a+b/00/1.trk",
                "#[discovered]\na://1 <=> b://1\n\na://1 :: episode(episode=1..24) <=> b://1 :: episode(episode=1..24)\n",
            )],
        )?;
        let head = commit(
            &repository,
            "2026-12-23T22:00:00Z",
            &[(
                "mappings/a+b/00/2.trk",
                "#[discovered]\na://3 <=> b://3\n\na://4 <=> b://4\n",
            )],
        )?;
        let location = Location::new(repository.root().to_str().unwrap(), "main")?;
        changelog.record_mappings(&location, &head).await?;
        changelog.record_mappings(&location, &head).await?;

        let newest = changelog.page(None, 1).await?;
        assert_eq!(newest.days[0].day, day(SECOND));
        assert_eq!(totals(&newest.days[0]), [("a+b", 1, 1, 1)]);
        assert_eq!((newest.later, newest.earlier), (None, Some(day(FIRST))));
        assert_eq!(newest.first, Some(day(FIRST)));
        assert_eq!(newest.last, Some(day(SECOND)));
        for date in ["2026-12-22", FIRST, "2026-12-01"] {
            let page = changelog.page(Some(day(date)), 1).await?;
            assert_eq!(page.days[0].day, day(FIRST));
            assert_eq!(totals(&page.days[0]), [("a", 1, 0, 0), ("a+b", 3, 0, 0)]);
            assert_eq!((page.later, page.earlier), (Some(day(SECOND)), None));
        }

        let history = History::open(&location)?;
        let page = async |date, change, sources, offset, limit| {
            changelog
                .mappings(
                    &history,
                    Selection {
                        day: day(date),
                        change,
                        sources,
                        offset,
                        limit,
                    },
                )
                .await
        };
        let added = |mappings: Vec<Mapping>| {
            mappings
                .iter()
                .map(|mapping| statements(mapping.after()))
                .collect::<Vec<_>>()
        };
        let all = added(page(FIRST, Change::Added, None, 0, 10).await?);
        assert_eq!(all.len(), 4);
        assert_eq!(all[0], "a://1 => a://9");
        for offset in 0..4 {
            assert_eq!(
                added(page(FIRST, Change::Added, None, offset, 2).await?),
                all[offset..(offset + 2).min(4)]
            );
        }
        assert_eq!(
            added(page(FIRST, Change::Added, Some("a+b"), 1, 10).await?),
            all[2..]
        );
        assert!(page(FIRST, Change::Removed, None, 0, 10).await?.is_empty());

        let updated = page(SECOND, Change::Updated, None, 0, 10).await?;
        assert_eq!(updated.len(), 1);
        assert_eq!(
            statements(updated[0].added()),
            "a://1 :: episode(episode=1..24) <=> b://1 :: episode(episode=1..24)"
        );
        assert_eq!(
            statements(updated[0].removed()),
            "a://1 :: episode(episode=1..12) <=> b://1 :: episode(episode=1..12)"
        );
        let removed = page(SECOND, Change::Removed, None, 0, 10).await?;
        assert_eq!(statements(removed[0].before()), "a://2 <=> b://2");
        Ok(())
    })
}

#[test]
fn later_commits_extend_the_day_and_rewritten_history_starts_over() -> Result<()> {
    with_changelog(async |changelog| {
        let repository = Repository::example();
        let shard = "mappings/a+b/00/1.trk";
        let location = Location::new(repository.root().to_str().unwrap(), "main")?;
        let first = commit(&repository, "2026-12-21T09:00:00Z", &[])?;
        changelog.record_mappings(&location, &first).await?;
        assert_eq!(changelog.page(None, 10).await?.days, []);

        let next = commit(
            &repository,
            "2026-12-21T10:00:00Z",
            &[(shard, "a://1 <=> b://1\n")],
        )?;
        changelog.record_mappings(&location, &next).await?;
        let next = commit(
            &repository,
            "2026-12-20T10:00:00Z",
            &[(shard, "a://2 <=> b://2\n")],
        )?;
        changelog.record_mappings(&location, &next).await?;
        let days = changelog.page(None, 10).await?.days;
        assert_eq!(days.len(), 1);
        assert_eq!(days[0].day, day(FIRST));
        assert_eq!(totals(&days[0]), [("a+b", 1, 0, 0)]);

        repository.run(&["reset", "--hard", first.as_str()]);
        let rewritten = commit(
            &repository,
            "2026-12-23T10:00:00Z",
            &[(shard, "a://3 <=> b://3\n\na://4 <=> b://4\n")],
        )?;
        changelog.record_mappings(&location, &rewritten).await?;
        let days = changelog.page(None, 10).await?.days;
        assert_eq!(days.len(), 1);
        assert_eq!(days[0].day, day(SECOND));
        assert_eq!(totals(&days[0]), [("a+b", 2, 0, 0)]);
        Ok(())
    })
}

#[test]
fn entries_count_net_changes_to_root_records_since_the_last_sync() -> Result<()> {
    fixture::install();
    let source = definition("example.left").unwrap();
    let db = Database::start();
    let runtime = runtime()?;
    let changelog = runtime.block_on(open(&db))?;
    let mut store = PostgresStore::connect(db.url.as_str(), source.namespace, source.domains)?;
    store.begin()?;
    let mut publish = |updates: &[(&str, Option<&str>)]| {
        let updates = updates
            .iter()
            .map(|(key, title)| {
                let update = match title {
                    Some(title) => Update::record(&json!({"title": title}), json!({})),
                    None => Update::deletion(&json!({"title": key}), json!({})),
                };
                Ok(((*key).to_owned(), update?))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        store.commit(storage::Commit {
            state: &json!({}),
            batch: &Batch { updates },
            seen: &[],
            run_id: "changelog",
        })
    };
    let record = |complete| -> Result<Vec<EntryChanges>> {
        runtime.block_on(async {
            changelog.record_entries(source, complete).await?;
            let days = changelog.page(None, 10).await?.days;
            Ok(days.into_iter().flat_map(|day| day.entries).collect())
        })
    };
    let changes = |added, updated, removed, complete| EntryChanges {
        source: source.namespace.into(),
        added,
        updated,
        removed,
        complete,
    };

    assert_eq!(record(false)?, []);
    publish(&[
        ("item:1", Some("First")),
        ("item:2", Some("Second")),
        ("item:3", Some("Third")),
        ("part:1", Some("Part")),
    ])?;
    publish(&[("item:1", Some("Renamed")), ("item:3", None)])?;
    assert_eq!(record(false)?, [changes(2, 0, 0, false)]);

    publish(&[
        ("item:1", Some("Changed")),
        ("item:2", None),
        ("item:3", Some("Returned")),
        ("part:1", Some("Changed")),
    ])?;
    publish(&[("item:1", Some("Changed again"))])?;
    assert_eq!(record(true)?, [changes(3, 1, 1, true)]);
    assert_eq!(record(true)?, [changes(3, 1, 1, true)]);
    Ok(())
}
