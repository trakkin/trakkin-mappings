use std::collections::BTreeMap;

use serde_json::json;
use trakkin_mappings_source::{
    projection::{alignment, structural_fingerprint, structure},
    registry::install,
    storage::{
        Batch, Commit, PostgresStore, Update, with_observations, with_read_only_observations,
    },
    testing::{Database, publish},
};

#[test]
fn resolves_every_structural_view_and_preserves_listing_disagreement() {
    install(&[source_tmdb::DEFINITION]);
    let database = Database::start();
    let url = database.url.as_str();
    let source = "org.themoviedb";
    let mut store =
        PostgresStore::connect(url, source, &["tv", "season", "episode", "episode_group"]).unwrap();
    store.begin().unwrap();
    let season = json!({"id":10,"season_number":1,"episodes":[
        {"id":20,"season_number":1,"episode_number":1,"name":"First listing"},
        {"id":11,"season_number":1,"episode_number":2,"name":"Second listing"}
    ]});
    publish(
        &mut store,
        &[
            (
                "tv:1",
                json!({"id":1,"seasons":[{"id":10,"season_number":1,"episode_count":2}],"episode_groups":{"results":[{"id":"alternate","type":3}]}}),
                json!({}),
            ),
            ("season:10", season.clone(), json!({"parent":"tv:1"})),
            (
                "episode:20",
                json!({"id":20,"show_id":1,"season_number":1,"episode_number":1,"name":"Standalone first","runtime":24,"air_date":"2026-01-01"}),
                json!({"parent":"tv:1","season_id":10}),
            ),
            (
                "episode_group:alternate",
                json!({"id":"alternate","groups":[{"order":0,"episodes":[{"id":20,"order":0,"name":"Alternative listing"}]}]}),
                json!({"parent":"tv:1"}),
            ),
            (
                "episode_group:unlisted",
                json!({"id":"unlisted","groups":[{"order":108.5,"episodes":[{"id":20,"order":3}]}]}),
                json!({"parent":"tv:1"}),
            ),
        ],
    );
    let revision = store.revision().unwrap();
    with_observations(url, |reader| {
        let target = "episode".parse()?;
        let page = alignment::page(
            reader,
            &"org.themoviedb://season/10".parse()?,
            &target,
            None,
        )?;
        assert_eq!(page.revision, revision);
        assert!(page.complete);
        assert_eq!(
            page.rows[0].reference.as_ref().unwrap().as_str(),
            "org.themoviedb://episode/20"
        );
        assert_eq!(
            page.rows[0].detail.as_ref().unwrap().duration_seconds,
            Some(1440)
        );
        assert_eq!(
            page.rows[0].listing.as_ref().unwrap().titles,
            ["First listing"]
        );
        let group = alignment::page(
            reader,
            &"org.themoviedb://episode_group/alternate".parse()?,
            &target,
            None,
        )?;
        assert_eq!(
            group.rows[0].listing.as_ref().unwrap().titles,
            ["Alternative listing"]
        );
        let between = structure(
            reader,
            &"org.themoviedb://episode_group/unlisted".parse()?,
            &target,
        )?;
        assert!(between.complete);
        assert_eq!(
            between
                .units
                .iter()
                .map(|unit| (unit.at["group"].as_str(), unit.at["episode"].as_str()))
                .collect::<Vec<_>>(),
            [("108.5", "3")]
        );
        Ok(())
    })
    .unwrap();

    let before = store.get("season:10").unwrap().unwrap();
    let mut edited = season;
    edited["episodes"][0]["name"] = json!("Renamed");
    publish(
        &mut store,
        &[("season:10", edited.clone(), json!({"parent":"tv:1"}))],
    );
    let metadata = store.get("season:10").unwrap().unwrap();
    assert_eq!(
        structural_fingerprint(source, &before).unwrap(),
        structural_fingerprint(source, &metadata).unwrap()
    );
    edited["episodes"][0]["episode_number"] = json!(3);
    publish(
        &mut store,
        &[("season:10", edited, json!({"parent":"tv:1"}))],
    );
    let moved = store.get("season:10").unwrap().unwrap();
    assert_ne!(
        structural_fingerprint(source, &before).unwrap(),
        structural_fingerprint(source, &moved).unwrap()
    );
    publish(
        &mut store,
        &[(
            "episode_group:unlisted",
            json!({"id":"unlisted","groups":[]}),
            json!({"parent":"tv:1"}),
        )],
    );
    with_observations(url, |reader| {
        let target = "episode".parse()?;
        let alternate = alignment::page(
            reader,
            &"org.themoviedb://episode_group/alternate".parse()?,
            &target,
            None,
        )?;
        let emptied = alignment::page(
            reader,
            &"org.themoviedb://episode_group/unlisted".parse()?,
            &target,
            None,
        )?;
        assert_eq!(alternate.rows.len(), 1);
        assert!(emptied.rows.is_empty());
        Ok(())
    })
    .unwrap();
}

#[test]
fn show_pages_skip_a_listed_season_that_is_stored_as_absent() {
    install(&[source_tmdb::DEFINITION]);
    let database = Database::start();
    let url = database.url.as_str();
    let mut store =
        PostgresStore::connect(url, "org.themoviedb", &["tv", "season", "episode"]).unwrap();
    store.begin().unwrap();
    publish(
        &mut store,
        &[
            (
                "tv:1",
                json!({"id":1,"seasons":[
                    {"id":10,"season_number":1,"episode_count":1},
                    {"id":20,"season_number":2,"episode_count":9},
                    {"id":30,"season_number":3,"episode_count":1}]}),
                json!({}),
            ),
            (
                "season:10",
                json!({"id":10,"season_number":1,"episodes":[{"id":100,"season_number":1,"episode_number":1}]}),
                json!({"parent":"tv:1"}),
            ),
            (
                "season:30",
                json!({"id":30,"season_number":3,"episodes":[{"id":300,"season_number":3,"episode_number":1}]}),
                json!({"parent":"tv:1"}),
            ),
        ],
    );
    store
        .commit(Commit {
            state: &json!({}),
            batch: &Batch {
                updates: BTreeMap::from([(
                    "season:20".to_string(),
                    Update::deletion(
                        &json!({"reason":"not_found"}),
                        json!({"parent":"tv:1","address":"season:1/2"}),
                    )
                    .unwrap(),
                )]),
            },
            seen: &[],
            run_id: "alignment-fixture",
        })
        .unwrap();
    let root = "org.themoviedb://tv/1".parse().unwrap();
    for (target, expected) in [
        ("season", vec!["10", "20", "30"]),
        ("episode", vec!["100", "300"]),
    ] {
        let target = target.parse().unwrap();
        let page = with_read_only_observations(url, |reader| {
            alignment::page(reader, &root, &target, None)
        })
        .unwrap();
        let rows: Vec<_> = page
            .rows
            .iter()
            .map(|row| {
                row.reference
                    .as_ref()
                    .unwrap()
                    .as_str()
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(rows, expected, "{target}");
        assert!(page.next.is_none(), "{target}");
    }
}

#[test]
fn long_show_pages_fit_the_web_read_budget() {
    install(&[source_tmdb::DEFINITION]);
    let database = Database::start();
    let url = database.url.as_str();
    let mut store = PostgresStore::connect(
        url,
        "org.themoviedb",
        &["tv", "season", "episode", "episode_group"],
    )
    .unwrap();
    store.begin().unwrap();
    let count = |season| if season == 1 { 1005 } else { 10 };
    let seasons: Vec<_> = (1..=60)
        .map(|season| json!({"id":season,"season_number":season,"episode_count":count(season)}))
        .collect();
    let mut fixtures = vec![("tv:1".into(), json!({"id":1,"seasons":seasons}), json!({}))];
    for season in 1..=60 {
        let episodes: Vec<_> = (1..=count(season)).map(|episode| json!({
            "id":season * 10000 + episode,"season_number":season,"episode_number":episode,"name":format!("Episode {episode}")
        })).collect();
        fixtures.push((
            format!("season:{season}"),
            json!({"id":season,"season_number":season,"episodes":episodes}),
            json!({"parent":"tv:1"}),
        ));
    }
    publish(
        &mut store,
        &fixtures
            .iter()
            .map(|(key, payload, metadata)| (key.as_str(), payload.clone(), metadata.clone()))
            .collect::<Vec<_>>(),
    );
    let root = "org.themoviedb://tv/1".parse().unwrap();
    let target = "episode".parse().unwrap();
    let first =
        with_observations(url, |reader| alignment::page(reader, &root, &target, None)).unwrap();
    assert_eq!(first.rows.len(), 1000);
    assert_eq!(
        first.rows[0].reference.as_ref().unwrap().as_str(),
        "org.themoviedb://episode/10001"
    );
    assert_eq!(
        first.rows[999].reference.as_ref().unwrap().as_str(),
        "org.themoviedb://episode/11000"
    );
    let second = with_observations(url, |reader| {
        alignment::page(reader, &root, &target, first.next.as_deref())
    })
    .unwrap();
    assert_eq!(second.rows.len(), 595);
    assert_eq!(
        second.rows[0].reference.as_ref().unwrap().as_str(),
        "org.themoviedb://episode/11001"
    );
    assert_eq!(
        second.rows[0].listing.as_ref().unwrap().titles,
        ["Episode 1001"]
    );
    assert_eq!(first.revision, second.revision);
}
