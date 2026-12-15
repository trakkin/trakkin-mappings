use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use trakkin_fixtures::{
    SECOND_PART,
    Service::{self, AnimeTracker, MediaServer, TvTracker},
    Universe,
};

use crate::{
    Discovered, FetchRequest, Mode, ObservedRecord, Page, Report, Source, SyncOptions,
    registry::{Catalogue, SourceDefinition},
    storage::{PostgresStore, index_native},
    sync,
    testing::fixture,
};

const SERIES: Catalogue = Catalogue::new("series", &["series"]);
const CHANGING_SERIES: u32 = 8;

pub static SOURCES: [SourceDefinition; 3] =
    [series(TvTracker), series(AnimeTracker), series(MediaServer)];

struct Feed<'a> {
    world: &'a Universe,
    service: Service,
    updated: bool,
    previous: Option<bool>,
}

const fn series(service: Service) -> SourceDefinition {
    SourceDefinition {
        domains: SERIES.domains,
        catalogues: &[SERIES],
        ..fixture::source(service.id())
    }
}

impl Feed<'_> {
    fn count(&self) -> u32 {
        match self.service {
            MediaServer => self.world.pairs().min(1),
            AnimeTracker => self.world.pairs() + u32::from(self.world.split()),
            _ => self.world.pairs(),
        }
    }

    fn payload(&self, id: u32) -> Result<Value> {
        let item = self
            .world
            .entry(self.service, id)
            .context("Unknown series")?;
        let mut title = item.title;
        let mut year = item.year;
        let mut links = vec![];
        let split = self.world.split() && id == 1;
        if self.service == TvTracker
            && !split
            && !id.is_multiple_of(3)
            && !(id == CHANGING_SERIES && self.updated)
        {
            links.push(AnimeTracker.reference(id));
        }
        if self.service == AnimeTracker {
            if id == 5 {
                year += 10;
            }
            if id.is_multiple_of(11) {
                title.push_str(" (remastered)");
            }
            if id.is_multiple_of(17) {
                links.push(TvTracker.reference(id - 1));
            }
            if id.is_multiple_of(19) {
                title = self.world.title(id - 1);
            }
        }
        Ok(json!({
            "id": id, "title": title, "kind": "show", "status": "finished",
            "first_date": format!("{year}-01-01"), "episodes": item.total / item.scale, "links": links,
        }))
    }
}

impl Source for Feed<'_> {
    fn source(&self) -> &str {
        self.service.id()
    }

    fn replication_catalogue(&self) -> Option<Catalogue> {
        Some(SERIES)
    }

    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str> {
        key.split_once(':')
            .map(|(kind, _)| kind)
            .filter(|kind| *kind == "series")
    }

    fn restore(&mut self, checkpoint: &Value) -> Result<()> {
        self.previous = checkpoint.as_bool();
        Ok(())
    }

    fn checkpoint(&self) -> Value {
        json!(self.updated)
    }

    fn discover(&mut self, mode: Mode, _: Option<i64>, cursor: &Value, _: i64) -> Result<Page> {
        if mode == Mode::Incremental {
            let mut page = Page::default();
            if self.service == TvTracker
                && self.previous != Some(self.updated)
                && self.count() >= CHANGING_SERIES
            {
                page.changes
                    .push(Discovered::fetch(format!("series:{CHANGING_SERIES}")));
            }
            return Ok(page);
        }
        let first = match cursor {
            Value::Null => 1,
            _ => cursor
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| (1..=self.count()).contains(n))
                .context("Invalid demo catalog cursor")?,
        };
        let end = (first + 500).min(self.count() + 1);
        let changes = (first..end)
            .map(|n| {
                let id = if n > self.world.pairs() {
                    SECOND_PART
                } else {
                    n
                };
                Discovered::fetch(format!("series:{id}"))
            })
            .collect();
        Ok(Page {
            changes,
            next: (end <= self.count()).then(|| json!(end)),
            ..Default::default()
        })
    }

    fn fetch(&mut self, requests: &[FetchRequest]) -> Result<Vec<Option<ObservedRecord>>> {
        requests
            .iter()
            .map(|r| {
                let id = r
                    .key
                    .strip_prefix("series:")
                    .context("Invalid key")?
                    .parse()?;
                Ok(Some(self.payload(id)?.into()))
            })
            .collect()
    }
}

pub fn ingest(
    url: &str,
    world: &Universe,
    updated: bool,
    selected: Option<&str>,
    mut started: impl FnMut(Service) -> Result<()>,
) -> Result<Vec<(Service, Report)>> {
    let mut reports = Vec::new();
    for service in [TvTracker, AnimeTracker, MediaServer] {
        if selected.is_some_and(|name| name != service.id()) {
            continue;
        }
        started(service)?;
        let mut feed = Feed {
            world,
            service,
            updated,
            previous: None,
        };
        let mut store = PostgresStore::connect(url, feed.source(), SERIES.domains)?;
        let result = sync(
            &mut feed,
            &mut store,
            SyncOptions::default(),
            chrono::Utc::now().timestamp(),
            |_, _| {},
        )?;
        ensure!(result.report.complete, "{service} sync incomplete");
        index_native(url, feed.source())?;
        reports.push((service, result.report));
    }
    ensure!(!reports.is_empty(), "Unknown demo source");
    Ok(reports)
}

#[test]
fn pages_include_the_split_entry_and_resume_at_the_last_link_revision() -> Result<()> {
    use crate::{registry::Definitions, testing::Database};
    let database = Database::start();
    let url = database.url.as_str();
    let world = trakkin_fixtures::Options::default().universe(None)?;
    let definitions = Definitions::new(None, &SOURCES)?;
    let changes = |updated| -> Result<Vec<_>> {
        let reports = definitions.run(|| ingest(url, &world, updated, None, |_| Ok(())))?;
        Ok(reports
            .into_iter()
            .filter(|(_, report)| report.changed > 0)
            .map(|(service, report)| (service, report.changed))
            .collect())
    };
    let pairs = u64::from(world.pairs());
    assert_eq!(
        changes(false)?,
        [
            (TvTracker, pairs),
            (AnimeTracker, pairs + 1),
            (MediaServer, 1)
        ]
    );
    let links = || -> Result<Value> {
        let mut store = PostgresStore::connect(url, TvTracker.id(), SERIES.domains)?;
        Ok(store.get("series:8")?.unwrap().payload["links"].clone())
    };
    let initial = json!([AnimeTracker.reference(8)]);
    assert_eq!(links()?, initial);
    assert_eq!(changes(true)?, [(TvTracker, 1)]);
    assert_eq!(links()?, json!([]));
    assert!(changes(true)?.is_empty());
    assert_eq!(changes(false)?, [(TvTracker, 1)]);
    assert_eq!(links()?, initial);
    Ok(())
}
