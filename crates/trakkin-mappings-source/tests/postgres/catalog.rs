use serde_json::{Value, json};
use trakkin_mappings_source::{
    Mode, SyncOptions,
    projection::{Outline, coords},
    storage::{
        catalog::Catalog,
        filters::{self, Field, Filters, Links},
        search::Search,
        with_observations,
    },
    testing::{Database, filter_query, fixture, publish_source},
};

use super::{Fixture, database, reopen};

fn catalog(sources: &[(&str, &[(&str, Value)])]) -> (Database, tokio::runtime::Runtime, Catalog) {
    fixture::install();
    let database = Database::start();
    let url = database.url.as_str();
    for (source, records) in sources {
        let records = records
            .iter()
            .map(|(key, payload)| (*key, payload.clone(), json!({})))
            .collect::<Vec<_>>();
        publish_source(url, source, &["item", "part"], &records);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let catalog = Catalog::new(runtime.block_on(sqlx::PgPool::connect(url)).unwrap());
    (database, runtime, catalog)
}

async fn ids(catalog: &Catalog, search: &Search<'_>, size: u32) -> Vec<String> {
    let mut ids = Vec::new();
    let mut after = None;
    loop {
        let page = catalog.search(search, after, size).await.unwrap();
        ids.extend(page.entries.iter().map(|entry| {
            let reference = entry.reference.as_str();
            reference.rsplit_once('/').unwrap().1.to_owned()
        }));
        after = page.next;
        if after.is_none() {
            return ids;
        }
    }
}

#[test]
fn searches_rank_titles_before_words_and_mapped_entries_before_others() {
    let film = |id: u32, title: &str, date: &str| json!({"id":id,"kind":"film","title":title,"first_date":date});
    let (_database, runtime, catalog) = catalog(&[(
        "example.left",
        &[
            ("item:1", film(1, "The Blue Sky", "2025-01-01")),
            ("item:2", film(2, "Blue Sky Returns", "2020-01-01")),
            ("item:3", film(3, "Blue: Sky", "2001-01-01")),
            ("item:4", film(4, "Blue Sky", "1999-01-01")),
            ("item:5", film(5, "Blue Skies", "2021-01-01")),
            ("item:6", film(6, "Sky", "2021-01-01")),
            (
                "item:7",
                json!({"id":7,"kind":"film","title":"Aoi Sora","native_title":"\u{9752}\u{3044}\u{7a7a}"}),
            ),
        ],
    )]);
    runtime.block_on(async {
        let mut search = Search {
            term: "blue sky",
            ..Default::default()
        };
        for size in [1, 2, 10] {
            assert_eq!(ids(&catalog, &search, size).await, ["3", "4", "2", "1"]);
        }
        assert_eq!(
            catalog.search(&search, None, 1).await.unwrap().total,
            Some(4)
        );
        search.links = Links::new(
            "(SELECT 'example.left://item/4' AS reference, ARRAY['example.right'] AS sources)",
        );
        assert_eq!(ids(&catalog, &search, 10).await, ["4", "3", "2", "1"]);
        for (term, expected) in [
            ("BL sk", vec!["5", "2", "1", "3", "4"]),
            ("sky blues", vec![]),
            ("\u{9752}\u{3044}", vec!["7"]),
            ("4", vec!["4"]),
            ("example.left://item/6", vec!["6"]),
            ("example.right://item/6", vec![]),
            ("...", vec![]),
        ] {
            let search = Search {
                term,
                ..Default::default()
            };
            let mut found = ids(&catalog, &search, 10).await;
            if term == "BL sk" {
                found.sort_by_key(|id| expected.iter().position(|other| other == id));
            }
            assert_eq!(found, expected, "{term}");
        }
    });
}

#[test]
fn listings_start_with_the_newest_release_and_end_with_undated_entries() {
    let film = |id: u32, date: Option<&str>| json!({"id":id,"kind":"film","first_date":date});
    let (_database, runtime, catalog) = catalog(&[
        (
            "example.left",
            &[
                ("item:1", film(1, None)),
                ("item:2", film(2, Some("2001-01-01"))),
                ("item:3", film(3, Some("9001-01-01"))),
                ("item:4", film(4, Some("2020-01-01"))),
            ],
        ),
        (
            "example.right",
            &[
                ("item:5", film(5, Some("9000-01-01"))),
                ("item:6", film(6, Some("2020-01-01"))),
                ("item:7", film(7, None)),
                ("part:8", json!({"id":8,"kind":"part"})),
            ],
        ),
    ]);
    runtime.block_on(async {
        let search = Search::default();
        for size in [1, 3, 10] {
            assert_eq!(
                ids(&catalog, &search, size).await,
                ["6", "4", "2", "5", "3", "7", "1"]
            );
        }
        let counts = catalog.entry_counts().await.unwrap();
        assert_eq!(counts["example.left"]["Film"], 4);
        assert_eq!(counts["example.right"].len(), 1);
    });
}

#[test]
fn filters_apply_to_listings_and_searches_alike() {
    let (_database, runtime, catalog) = catalog(&[
        (
            "example.left",
            &[
                (
                    "item:1",
                    json!({"id":1,"kind":"show","title":"Blue Sky","format":"TV_100%","episodes":12,"first_date":"2020-04-01"}),
                ),
                (
                    "item:2",
                    json!({"id":2,"kind":"film","title":"Blue Sea","format":"Movie","first_date":"2019-12-31"}),
                ),
                (
                    "item:3",
                    json!({"id":3,"kind":"film","native_title":"Blue"}),
                ),
            ],
        ),
        (
            "example.right",
            &[(
                "item:4",
                json!({"id":4,"kind":"show","title":"Blue","episodes":24,"first_date":"2021-01-01"}),
            )],
        ),
    ]);
    runtime.block_on(async {
        let sources = catalog.sources().await.unwrap();
        assert_eq!(sources, ["example.left", "example.right"]);
        let observed = catalog.observed_fields().await.unwrap();
        assert_eq!(observed.types, ["Film", "Show"]);
        let mut fields = filters::fields(&sources, &observed.types);
        fields.extend(observed.metadata);
        let offers = |fields: &[Field], name: &str| fields.iter().any(|field| field.name == name);
        assert!(offers(&fields, "example.right.episode_count"));
        assert!(!offers(&fields, "example.right.format"));
        let links = Links::new(
            "(SELECT * FROM (VALUES
                 ('example.left://item/1', ARRAY['example.right']),
                 ('example.right://item/4', ARRAY['example.left'])
             ) AS links (reference, sources))",
        );
        for (mode, chips, expected) in [
            ("all", vec![("title", "eq", vec!["blue sky"])], vec!["1"]),
            (
                "all",
                vec![("title", "ne", vec!["blue sky"])],
                vec!["4", "2", "3"],
            ),
            ("all", vec![("title", "ct", vec!["E S"])], vec!["1", "2"]),
            ("all", vec![("title", "ol", vec!["*se?"])], vec!["2"]),
            ("all", vec![("type", "eq", vec!["Show"])], vec!["4", "1"]),
            ("all", vec![("type", "ni", vec!["Show"])], vec!["2", "3"]),
            ("all", vec![("year", "eq", vec!["2020"])], vec!["1"]),
            (
                "all",
                vec![("year", "il", vec!["2019", "2021"])],
                vec!["4", "2"],
            ),
            (
                "all",
                vec![("year", "bt", vec!["2019", "2020"])],
                vec!["1", "2"],
            ),
            ("all", vec![("year", "ge", vec!["2020"])], vec!["4", "1"]),
            (
                "all",
                vec![("year", "ne", vec!["2020"])],
                vec!["4", "2", "3"],
            ),
            ("all", vec![("year", "nl", vec![])], vec!["3"]),
            (
                "all",
                vec![("source", "ne", vec!["example.left"])],
                vec!["4"],
            ),
            (
                "all",
                vec![("mapped", "eq", vec!["example.right"])],
                vec!["1"],
            ),
            (
                "all",
                vec![("mapped", "ne", vec!["example.right"])],
                vec!["4", "2", "3"],
            ),
            ("all", vec![("mapped", "nn", vec![])], vec!["4", "1"]),
            ("all", vec![("mapped", "nl", vec![])], vec!["2", "3"]),
            ("all", vec![("id", "il", vec!["1", "4"])], vec!["4", "1"]),
            (
                "all",
                vec![("reference", "ol", vec!["example.left://*/?"])],
                vec!["1", "2", "3"],
            ),
            (
                "all",
                vec![("example.left.format", "eq", vec!["tv_100%"])],
                vec!["1"],
            ),
            (
                "all",
                vec![("example.left.format", "ct", vec!["_100%"])],
                vec!["1"],
            ),
            (
                "all",
                vec![("example.left.format", "ol", vec!["tv_1??%"])],
                vec!["1"],
            ),
            (
                "all",
                vec![("example.left.format", "ni", vec!["movie"])],
                vec!["1"],
            ),
            (
                "all",
                vec![("example.left.format", "nl", vec![])],
                vec!["3"],
            ),
            (
                "all",
                vec![("example.left.episode_count", "eq", vec!["12.0"])],
                vec!["1"],
            ),
            (
                "all",
                vec![("example.left.episode_count", "bt", vec!["9", "12"])],
                vec!["1"],
            ),
            (
                "all",
                vec![("example.left.episode_count", "ge", vec!["13"])],
                vec![],
            ),
            (
                "all",
                vec![
                    ("type", "eq", vec!["Show"]),
                    ("example.left.format", "eq", vec!["tv_100%"]),
                    ("example.left.episode_count", "ge", vec!["12"]),
                ],
                vec!["1"],
            ),
            (
                "any",
                vec![
                    ("example.left.format", "eq", vec!["movie"]),
                    ("example.right.episode_count", "nn", vec![]),
                    ("title", "eq", vec!["nothing"]),
                ],
                vec!["4", "2"],
            ),
        ] {
            let chips = chips
                .iter()
                .map(|(field, op, values)| (*field, *op, values.as_slice()))
                .collect::<Vec<_>>();
            let raw = filter_query(mode, &chips);
            let mut search = Search {
                term: "",
                filters: Filters::parse(&raw, &fields).unwrap(),
                links,
            };
            for size in [1, 10] {
                assert_eq!(ids(&catalog, &search, size).await, expected, "{raw}");
            }
            search.term = "blue";
            let mut found = ids(&catalog, &search, 1).await;
            found.sort_by_key(|id| expected.iter().position(|other| other == id));
            assert_eq!(found, expected, "{raw}");
        }
        let any = filter_query(
            "any",
            &[("title", "eq", &["blue sky"]), ("id", "il", &["2", "4"])],
        );
        let filters = Filters::parse(&any, &fields).unwrap();
        let left = || filters.clone().from_source("example.left".into());
        for (filters, expected) in [
            (filters.clone(), vec!["4", "1", "2"]),
            (left(), vec!["1", "2"]),
            (left().unmapped(None), vec!["2"]),
            (left().unmapped(Some("example.right".into())), vec!["2"]),
            (
                left().unmapped(Some("example.other".into())),
                vec!["1", "2"],
            ),
        ] {
            let search = Search {
                filters,
                links,
                ..Default::default()
            };
            assert_eq!(ids(&catalog, &search, 10).await, expected);
        }
    });
}

#[test]
fn outlines_nest_parts_and_make_room_for_positions_the_source_lacks() {
    let (database, ..) = catalog(&[(
        "example.left",
        &[
            (
                "item:1",
                json!({"id":1,"kind":"series","title":"Sky","parts":[2, 3]}),
            ),
            (
                "part:2",
                json!({"id":2,"kind":"part","number":0,"episodes":[{"id":4,"number":1}]}),
            ),
            (
                "part:3",
                json!({"id":3,"kind":"part","number":1,"episodes":[
                    {"id":5,"number":10,"title":"Last"}, {"id":6,"number":2,"title":"First"}]}),
            ),
        ],
    )]);
    let reference = "example.left://item/1".parse().unwrap();
    let mut outline = with_observations(database.url.as_str(), |reader| {
        Outline::read(reader, &reference, |_| false)
    })
    .unwrap();
    assert!(!outline.incomplete);
    assert_eq!(outline.view, coords(&[("order", "official".into())]));
    let path = |season: &str, episode: &str| {
        vec![
            ("season".parse().unwrap(), season.to_owned()),
            ("episode".parse().unwrap(), episode.to_owned()),
        ]
    };
    assert!(outline.find(&path("2", "1")).is_none());
    let added = outline.insert(&path("2", "1"));
    assert_eq!(outline.insert(&path("2", "1")), added);
    outline.sort();
    let values = |parts: &[usize]| {
        parts
            .iter()
            .map(|&part| outline.parts[part].value.as_str())
            .collect::<Vec<_>>()
    };
    let roots = outline.roots();
    assert_eq!(values(&roots), ["1", "2", "0"]);
    let season = &outline.parts[roots[0]];
    assert_eq!(values(&season.parts), ["2", "10"]);
    assert_eq!(outline.parts[season.parts[0]].details.titles, ["First"]);
}

#[test]
fn status_reports_successful_and_pending_domain_selections_without_loading_payloads() {
    let (database, source, mut store) = database("status");
    let empty = trakkin_mappings_source::status(&mut store).unwrap();
    assert_eq!(empty.source, source);
    assert_eq!(empty.revision, 0);
    assert!(empty.scopes.is_empty());
    drop(store);
    let mut media = reopen(&database, &source, &["media"]);
    Fixture::new(&source, &["media:1"])
        .sync(&mut media, SyncOptions::default(), 100)
        .unwrap();
    drop(media);
    let mut episodes = reopen(&database, &source, &["episode"]);
    let mut fixture = Fixture::new(&source, &["episode:1", "episode:2"]);
    fixture.batch_size = 1;
    fixture.fail_key = Some("episode:2".into());
    assert!(
        fixture
            .sync(&mut episodes, SyncOptions::default(), 200)
            .is_err()
    );
    let status = trakkin_mappings_source::status(&mut episodes).unwrap();
    assert_eq!(status.scopes.len(), 2);
    let pending = &status.scopes[0];
    assert_eq!(pending.domains, ["episode"]);
    assert!(!pending.initialized);
    let active = pending.active.as_ref().unwrap();
    assert_eq!(active.mode, Mode::Full);
    assert_eq!(active.started_at, 200);
    assert_eq!(active.report.fetched, 1);
    assert_eq!(active.report.changed, 1);
    assert!(!active.report.complete);
    let completed = &status.scopes[1];
    assert_eq!(completed.domains, ["media"]);
    assert!(completed.initialized);
    assert_eq!(completed.watermark, Some(100));
    assert!(completed.active.is_none());
    assert_eq!(completed.last_run.as_ref().unwrap().mode, Mode::Full);
    assert!(episodes.get("media:1").unwrap().is_none());
    assert!(episodes.get("episode:1").unwrap().is_some());
}
