use std::{collections::BTreeMap, sync::LazyLock};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use trakkin_fixtures::{
    SECOND_PART,
    Service::{self, AnimeTracker, MediaServer, TvTracker},
    Universe,
};

use crate::{
    Discovered, FetchRequest, Mode, ObservedRecord, Page, Report, Source, SyncOptions,
    registry::{Attribution, Catalogue, SourceDefinition},
    storage::{PostgresStore, index_native},
    sync,
    testing::fixture,
};

const SERIES: Catalogue = Catalogue::new("series", &["series"]);
const CHANGING_SERIES: u32 = 8;
const FORMATS: [&str; 3] = ["Series", "TV", "Web"];
const TAGS: [&str; 6] = [
    "Adventure",
    "Comedy",
    "Drama",
    "Mystery",
    "Romance",
    "School",
];

pub static SOURCES: [SourceDefinition; 3] = [
    series(
        TvTracker,
        "TV Tracker",
        "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><rect width='24' height='24' rx='6' fill='%232f6fed'/><rect x='5' y='7' width='14' height='9' rx='2' fill='white'/><path d='M9 19h6' stroke='white' stroke-width='2'/></svg>",
    ),
    series(
        AnimeTracker,
        "Anime Tracker",
        "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><rect width='24' height='24' rx='6' fill='%23e5487d'/><path d='M12 5l2 5 5 2-5 2-2 5-2-5-5-2 5-2z' fill='white'/></svg>",
    ),
    series(
        MediaServer,
        "Media Server",
        "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'><rect width='24' height='24' rx='6' fill='%23f0a020'/><path d='M9 7l8 5-8 5z' fill='white'/></svg>",
    ),
];

/// Entries with parts at several levels, which the shared universe has none of.
static SHOWCASE: LazyLock<BTreeMap<String, Vec<Value>>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("showcase.json")).expect("the showcase is valid")
});

struct Feed<'a> {
    world: &'a Universe,
    service: Service,
    updated: bool,
    previous: Option<bool>,
}

const fn series(service: Service, name: &'static str, icon_url: &'static str) -> SourceDefinition {
    SourceDefinition {
        icon_url: Some(icon_url),
        projection: match service {
            MediaServer => &fixture::DISCS,
            _ => &fixture::SEASONS,
        },
        attribution: Some(Attribution {
            name,
            url: "https://example.org/",
            note: "This catalog and its entries are made up for the demo.",
        }),
        domains: SERIES.domains,
        catalogues: &[SERIES],
        ..fixture::source(service.id())
    }
}

impl Feed<'_> {
    fn keys(&self) -> Vec<u32> {
        let pairs = self.world.pairs();
        let mut keys = match self.service {
            MediaServer => (1..=pairs.min(1)).collect::<Vec<_>>(),
            _ => (1..=pairs).collect(),
        };
        if self.service == AnimeTracker && self.world.split() {
            keys.push(SECOND_PART);
        }
        if pairs > 0 {
            let ids = self.showcase().iter().filter_map(|e| e["id"].as_u64());
            keys.extend(ids.filter_map(|id| u32::try_from(id).ok()));
        }
        keys
    }

    fn showcase(&self) -> &'static [Value] {
        SHOWCASE.get(self.service.id()).map_or(&[], Vec::as_slice)
    }

    fn payload(&self, id: u32) -> Result<Value> {
        if let Some(entry) = self.showcase().iter().find(|entry| entry["id"] == id) {
            return Ok(entry.clone());
        }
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
            "format": FORMATS[item.color as usize % FORMATS.len()],
            "tags": [TAGS[(item.color >> 8) as usize % TAGS.len()]],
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
                && self.world.pairs() >= CHANGING_SERIES
            {
                page.changes
                    .push(Discovered::fetch(format!("series:{CHANGING_SERIES}")));
            }
            return Ok(page);
        }
        let keys = self.keys();
        let first = match cursor {
            Value::Null => 0,
            _ => cursor
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| *n < keys.len())
                .context("Invalid demo catalog cursor")?,
        };
        let end = (first + 500).min(keys.len());
        Ok(Page {
            changes: keys[first..end]
                .iter()
                .map(|id| Discovered::fetch(format!("series:{id}")))
                .collect(),
            next: (end < keys.len()).then(|| json!(end)),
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
    let showcase = |service: Service| SHOWCASE[service.id()].len() as u64;
    assert_eq!(
        changes(false)?,
        [
            (TvTracker, pairs + showcase(TvTracker)),
            (AnimeTracker, pairs + 1 + showcase(AnimeTracker)),
            (MediaServer, 1 + showcase(MediaServer))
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
