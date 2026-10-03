use super::*;

fn listing(aid: u64, epno: &str, date: Option<&str>) -> (String, String) {
    let special = epno.starts_with('S');
    let kind = if special { 2 } else { 1 };
    let update = date
        .map(|date| format!(r#" update="{date}""#))
        .unwrap_or_default();
    let sibling = if special {
        r#"<episode id="62187"><epno type="2">S4</epno></episode>"#
    } else {
        ""
    };
    let details = format!(
        r#"<episodes>
        <episode id="23694"{update}>
          <epno type="{kind}">{epno}</epno><length>6</length>
          <airdate>2004-08-25</airdate><title xml:lang="en">Introduction I</title>
        </episode>
        {sibling}
    </episodes>"#
    );
    (format!("{aid}.xml"), anime_xml(aid, 1, &details))
}

#[test]
fn all_six_types_are_addressable_but_only_regular_episodes_drive_matching() {
    let db = Database::start();
    let mut store = store(&db);
    let (mut source, server) =
        serve_versions(vec![("v1", archive([("1.xml".into(), SERIES.into())]))]);
    refresh(&mut source, &mut store, 100).unwrap();
    server.join().unwrap();
    let parent = DEFINITION.reference_for_key("anime:1").unwrap();
    let raw = store.get("anime:1").unwrap().unwrap();
    let anime = Observation::project(&parent, &raw).unwrap();
    assert_eq!(anime.counts["episode"], 2);
    let item = anime.item(&raw).unwrap().unwrap();
    let children = store.children("anime:1", "").unwrap();
    assert_eq!(children.len(), 7);
    let parents = store.parents(&children).unwrap();
    assert_eq!(parents.len(), children.len());
    assert!(parents.values().all(|parent| parent == "anime:1"));
    with_observations(db.url.as_str(), |reader| {
        for (target, eid, number, epno) in [
            ("episode", 11, "1", "1"),
            ("special", 33, "1", "S1"),
            ("credit", 44, "1", "C1"),
            ("trailer", 55, "2", "T2"),
            ("parody", 66, "1", "P1"),
            ("other", 77, "1", "O1"),
        ] {
            assert_eq!(item.targets[target].comparable, target == "episode");
            let run = structure(reader, &parent, &target.parse()?)?;
            assert_eq!(run.units[0].at[target], number);
            let reference = run.units[0].reference.as_ref().unwrap();
            assert_eq!(reference.as_str(), format!("net.anidb://episode/{eid}"));
            let raw = store.get(&format!("episode:{eid}"))?.unwrap();
            let obs = Observation::project(reference, &raw)?;
            assert_eq!(obs.parent.as_ref(), Some(&parent));
            assert_eq!(
                obs.source_url.unwrap(),
                format!("https://anidb.net/episode/{eid}")
            );
            assert_eq!(raw.payload["epno"], epno);
        }
        Ok(())
    })
    .unwrap();
    let raw = store.get("episode:11").unwrap().unwrap();
    let reference = DEFINITION.reference_for_key(&raw.key).unwrap();
    let obs = Observation::project(&reference, &raw).unwrap();
    assert!(obs.item(&raw).unwrap().is_none());
    assert_eq!(obs.title_texts(), ["Beginning", "始まり"]);
    assert_eq!(obs.first_date.as_deref(), Some("2020-01-01"));
    let fields = &obs.fields;
    assert_eq!(fields["update"], "2024-05-10");
    assert_eq!(fields["episode_type"], "regular");
}

#[test]
fn newer_placement_moves_the_same_eid_and_keeps_evidence_and_numbering() {
    let db = Database::start();
    let mut store = store(&db);
    let old = listing(2605, "S1", Some("2005-08-26"));
    let new = listing(17269, "1", Some("2026-12-12"));
    let (mut source, server) = serve_versions(vec![
        ("before", archive([old.clone()])),
        ("move", archive([new.clone(), old.clone()])),
        ("reorder", archive([old, new])),
    ]);
    refresh(&mut source, &mut store, 100).unwrap();
    assert_eq!(
        store.get("episode:23694").unwrap().unwrap().metadata["parent"],
        "anime:2605"
    );
    refresh(&mut source, &mut store, 200).unwrap();
    let episode = store.get("episode:23694").unwrap().unwrap();
    assert_eq!(episode.metadata["parent"], "anime:17269");
    assert_eq!(
        store.parents(&["episode:23694".into()]).unwrap()["episode:23694"],
        "anime:17269"
    );
    assert_eq!(episode.payload["update"], "2026-12-12");
    assert_eq!(episode.payload["placements"][0]["epno"], "S1");
    assert_eq!(episode.payload["placements"][1]["epno"], "1");
    with_observations(db.url.as_str(), |reader| {
        let original = DEFINITION.reference_for_key("anime:2605")?;
        let replacement = DEFINITION.reference_for_key("anime:17269")?;
        let specials = structure(reader, &original, &"special".parse()?)?;
        assert_eq!(specials.units.len(), 1);
        assert_eq!(specials.units[0].at["special"], "4");
        let regular = structure(reader, &replacement, &"episode".parse()?)?;
        assert_eq!(
            regular.units[0].reference.as_ref().unwrap().as_str(),
            "net.anidb://episode/23694"
        );
        Ok(())
    })
    .unwrap();
    let reordered = refresh(&mut source, &mut store, 300).unwrap();
    assert_eq!(reordered.report.fetched, 0);
    assert_eq!(reordered.report.changed, 0);
    server.join().unwrap();
}

#[test]
fn only_a_unique_newest_date_can_resolve_competing_placements() {
    let db = Database::start();
    let mut store = store(&db);
    let old = listing(2605, "S1", Some("2005-08-26"));
    let second = |date| archive([old.clone(), listing(17269, "1", date)]);
    let three = archive([
        old.clone(),
        listing(17269, "1", Some("2005-08-26")),
        listing(18000, "2", Some("2026-12-12")),
    ]);
    let (mut source, server) = serve_versions(vec![
        ("before", archive([old.clone()])),
        ("tie", second(Some("2005-08-26"))),
        ("unknown", second(None)),
        ("invalid", second(Some("2026-02-30"))),
        ("newest", three),
        ("after", archive([old, entry(17269)])),
    ]);
    refresh(&mut source, &mut store, 100).unwrap();
    for now in [200, 300, 400] {
        refresh(&mut source, &mut store, now).unwrap();
        let episode = store.get("episode:23694").unwrap().unwrap();
        assert!(!episode.deleted);
        assert!(episode.metadata.get("parent").is_none());
        assert!(store.parents(&["episode:23694".into()]).unwrap().is_empty());
        assert_eq!(episode.payload["status"], "unresolved");
        assert_eq!(episode.payload["placements"].as_array().unwrap().len(), 2);
        assert_eq!(store.children("anime:2605", "").unwrap(), ["episode:62187"]);
        assert!(store.children("anime:17269", "").unwrap().is_empty());
        assert_eq!(
            store.get("anime:17269").unwrap().unwrap().payload["episodes"],
            json!([])
        );
    }
    refresh(&mut source, &mut store, 500).unwrap();
    assert_eq!(
        store.children("anime:18000", "").unwrap(),
        ["episode:23694"]
    );
    refresh(&mut source, &mut store, 600).unwrap();
    let episode = store.get("episode:23694").unwrap().unwrap();
    assert_eq!(episode.metadata["parent"], "anime:2605");
    assert!(episode.payload.get("placements").is_none());
    server.join().unwrap();
}

#[test]
fn a_partial_catalogue_cannot_trigger_mass_deletions_even_if_new_ids_mask_the_loss() {
    let db = Database::start();
    let mut store = store(&db);
    let baseline = archive([("1.xml".into(), SERIES.into()), entry(2), entry(3)]);
    let (mut source, server) = serve_versions(vec![
        ("complete", baseline.clone()),
        ("few-anime", archive([("1.xml".into(), SERIES.into())])),
        ("few-episodes", archive([entry(1), entry(2), entry(3)])),
        (
            "replaced",
            archive([("1.xml".into(), SERIES.into()), entry(4), entry(5)]),
        ),
        ("restored", baseline),
    ]);
    refresh(&mut source, &mut store, 100).unwrap();
    let revision = store.revision().unwrap();
    for (now, domain) in [(200, "anime"), (300, "episode"), (400, "anime")] {
        let err = refresh(&mut source, &mut store, now).unwrap_err();
        assert!(
            err.to_string()
                .contains(&format!("{domain} catalogue shrinkage"))
        );
        assert_eq!(store.revision().unwrap(), revision);
        assert!(!store.get("episode:11").unwrap().unwrap().deleted);
    }
    let summary = refresh(&mut source, &mut store, 500).unwrap();
    assert_eq!(summary.report.changed, 0);
    assert_eq!(
        server.join().unwrap(),
        [
            "",
            "\"complete\"",
            "\"complete\"",
            "\"complete\"",
            "\"complete\""
        ]
    );
}
