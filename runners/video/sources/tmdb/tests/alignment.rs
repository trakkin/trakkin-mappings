use std::collections::BTreeMap;

use serde_json::json;
use trakkin_mappings_source::{
    projection::{structural_fingerprint, structure},
    registry::install,
    storage::{Batch, Commit, PostgresStore, Update, with_observations},
    testing::{Database, publish},
};

#[test]
fn resolves_every_structural_view() {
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
    with_observations(url, |reader| {
        let target = "episode".parse()?;
        let listed = structure(reader, &"org.themoviedb://season/10".parse()?, &target)?;
        assert!(listed.complete);
        assert_eq!(
            listed.units[0].reference.as_ref().unwrap().as_str(),
            "org.themoviedb://episode/20"
        );
        assert_eq!(listed.units[0].details.titles, ["First listing"]);
        let group = structure(
            reader,
            &"org.themoviedb://episode_group/alternate".parse()?,
            &target,
        )?;
        assert_eq!(group.units[0].details.titles, ["Alternative listing"]);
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
        let alternate = structure(
            reader,
            &"org.themoviedb://episode_group/alternate".parse()?,
            &target,
        )?;
        let emptied = structure(
            reader,
            &"org.themoviedb://episode_group/unlisted".parse()?,
            &target,
        )?;
        assert_eq!(alternate.units.len(), 1);
        assert!(emptied.units.is_empty());
        Ok(())
    })
    .unwrap();
}

#[test]
fn show_structures_skip_a_listed_season_that_is_stored_as_absent() {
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
        let structure = with_observations(url, |reader| structure(reader, &root, &target)).unwrap();
        let units: Vec<_> = structure
            .units
            .iter()
            .map(|unit| {
                unit.reference
                    .as_ref()
                    .unwrap()
                    .as_str()
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(units, expected, "{target}");
    }
}
