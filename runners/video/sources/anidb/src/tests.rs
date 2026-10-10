mod episodes;

use std::{
    io::{Cursor, Write},
    net::TcpListener,
    panic::{AssertUnwindSafe, catch_unwind},
    thread,
};

use trakkin_mappings_source::{
    Phase, RunSummary, SyncOptions,
    projection::{Observation, RelationKind, TitleKind, structural_fingerprint, structure},
    registry::install,
    storage::{PostgresStore, Record, with_observations},
    sync,
    testing::{self, Database, read_request},
};
use zip::{ZipWriter, write::SimpleFileOptions};

use super::*;

const SERIES: &str = include_str!("../tests/fixtures/anime.xml");

fn anime_xml(id: u64, count: u64, details: &str) -> String {
    format!(
        r#"<anime id="{id}">
        <type>TV Series</type>
        <episodecount>{count}</episodecount>
        <titles><title type="main" xml:lang="en">Series {id}</title></titles>
        {details}
    </anime>"#
    )
}

fn record(xml: &str) -> Record {
    install(&[DEFINITION]);
    let document = anime::document(xml).unwrap();
    testing::record("anime:1", json!(anime::parse(&document, "1").unwrap()))
}

#[test]
fn projects_localized_titles_search_fields_and_anime_level_references() {
    let record = record(SERIES);
    let reference = DEFINITION.reference_for_key(&record.key).unwrap();
    let obs = Observation::project(&reference, &record).unwrap();
    assert_eq!(
        obs.title_texts(),
        ["Hoshi & Tsuki", "Stars and Moon", "星と月", "Alias"]
    );
    assert_eq!(obs.titles[0].kind, TitleKind::Romanized);
    assert_eq!(obs.source_url.as_deref(), Some("https://anidb.net/anime/1"));
    assert_eq!(
        obs.poster_url.as_deref(),
        Some("https://cdn.anidb.net/images/main/123.jpg")
    );
    assert_eq!(obs.relations[0].normalized, RelationKind::Sequel);
    assert_eq!(
        obs.relations[0].reference.to_string(),
        "net.anidb://anime/2"
    );
    let links: Vec<_> = obs
        .links
        .iter()
        .map(|link| link.reference.to_string())
        .collect();
    assert_eq!(
        links,
        [
            "com.imdb://title/tt0286390",
            "net.myanimelist://anime/290",
            "org.themoviedb://tv/26209"
        ]
    );
    let fields = &obs.fields;
    assert_eq!(fields["title_native"], "星と月");
    assert_eq!(fields["episode_count"], 2);
}

#[test]
fn ambiguous_and_malformed_resources_do_not_become_identifier_matches() {
    let xml = anime_xml(
        1,
        0,
        r#"
        <resources>
          <resource type="2">
            <externalentity><identifier>290</identifier></externalentity>
            <externalentity><identifier>291</identifier></externalentity>
          </resource>
          <resource type="43">
            <externalentity><identifier>tt0286390</identifier><identifier/></externalentity>
          </resource>
          <resource type="44">
            <externalentity><identifier>26209</identifier><identifier>season</identifier></externalentity>
          </resource>
        </resources>"#,
    );
    let record = record(&xml);
    let reference = DEFINITION.reference_for_key(&record.key).unwrap();
    assert!(
        Observation::project(&reference, &record)
            .unwrap()
            .links
            .is_empty()
    );
}

#[test]
fn alternate_movie_cuts_and_specials_do_not_invalidate_regular_episode_mappings() {
    let fingerprint = |regular, alternate, special| {
        let xml = format!(
            r#"<anime id="1">
            <type>Movie</type><episodecount>1</episodecount>
            <titles><title type="main">Film</title></titles>
            <episodes>
              <episode id="{regular}"><epno type="1">1</epno></episode>
              <episode id="{alternate}"><epno type="1">2</epno></episode>
              <episode id="{special}"><epno type="2">S1</epno></episode>
            </episodes>
        </anime>"#
        );
        structural_fingerprint(DEFINITION.namespace, &record(&xml)).unwrap()
    };
    assert_eq!(fingerprint(1, 2, 3), fingerprint(1, 4, 5));
    assert_ne!(fingerprint(1, 2, 3), fingerprint(4, 2, 3));
}

fn archive(entries: impl IntoIterator<Item = (String, String)>) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in entries {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn entry(id: u64) -> (String, String) {
    (format!("{id}.xml"), anime_xml(id, 0, ""))
}

fn store(db: &Database) -> PostgresStore {
    install(&[DEFINITION]);
    PostgresStore::connect(db.url.as_str(), DEFINITION.namespace, ANIME.domains).unwrap()
}

fn refresh(source: &mut AniDB, store: &mut PostgresStore, now: i64) -> Result<RunSummary> {
    sync(source, store, SyncOptions::default(), now, |_, _| {})
}

fn serve_versions(
    versions: Vec<(&'static str, Vec<u8>)>,
) -> (AniDB, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/anidb_dump.zip", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut validators = Vec::new();
        for (tag, body) in versions {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream);
            assert!(request.starts_with("GET /anidb_dump.zip "));
            let validator = request
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("if-none-match")
                        .then(|| value.trim())
                })
                .unwrap_or_default();
            validators.push(validator.to_owned());
            let etag = format!("\"{tag}\"");
            if validator == etag {
                write!(stream, "HTTP/1.1 304 Not Modified\r\nETag: {etag}\r\n\r\n").unwrap();
            } else {
                write!(stream, "HTTP/1.1 200 OK\r\nETag: {etag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                stream.write_all(&body).unwrap();
            }
        }
        validators
    });
    (AniDB::with_endpoint(&endpoint).unwrap(), server)
}

#[test]
fn sync_orders_regular_episodes_without_filling_gaps_or_counting_extras() {
    let db = Database::start();
    let mut store = store(&db);
    let partial = anime_xml(
        2,
        3,
        r#"
        <startdate>2020</startdate><enddate>2020-01-31</enddate>
        <episodes>
          <episode id="21"><epno type="1">1</epno></episode>
          <episode id="23"><epno type="1">3</epno></episode>
        </episodes>"#,
    );
    let body = archive([("1.xml".into(), SERIES.into()), ("2.xml".into(), partial)]);
    let (mut source, server) = serve_versions(vec![("v1", body)]);
    let summary = refresh(&mut source, &mut store, 100).unwrap();
    server.join().unwrap();
    assert_eq!(summary.report.requests, 1);
    assert_eq!(summary.report.changed, 11);

    let series = DEFINITION.reference_for_key("anime:1").unwrap();
    let partial = DEFINITION.reference_for_key("anime:2").unwrap();
    let record = store.get("anime:2").unwrap().unwrap();
    let obs = Observation::project(&partial, &record).unwrap();
    assert_eq!(obs.first_date, None);
    assert_eq!(obs.year, Some(2020));
    assert!(!obs.counts.contains_key("episode"));
    with_observations(db.url.as_str(), |reader| {
        let target = "episode".parse()?;
        let run = structure(reader, &series, &target)?;
        assert!(run.complete);
        assert_eq!(run.units.len(), 2);
        let unit = &run.units[0];
        assert_eq!(unit.at["episode"], "1");
        assert_eq!(unit.native_id.as_deref(), Some("11"));
        assert_eq!(
            unit.reference.as_ref().unwrap().as_str(),
            "net.anidb://episode/11"
        );
        assert_eq!(unit.details.titles, ["Beginning", "始まり"]);
        assert_eq!(unit.details.duration_seconds, Some(1500));
        assert_eq!(unit.details.date.as_deref(), Some("2020-01-01"));
        let run = structure(reader, &partial, &target)?;
        assert!(!run.complete);
        assert_eq!(run.units.len(), 2);
        assert_eq!(run.units[1].at["episode"], "3");
        Ok(())
    })
    .unwrap();
}

#[test]
fn conditional_refresh_skips_unchanged_records_and_reconciles_removed_ids() {
    let db = Database::start();
    let mut store = store(&db);
    let original = archive([entry(1), entry(2), entry(3)]);
    let changed = archive([entry(1), ("2.xml".into(), anime_xml(2, 12, "")), entry(4)]);
    let (source, server) = serve_versions(vec![
        ("v1", original.clone()),
        ("v1", original),
        ("v2", changed),
        ("v3", archive([entry(1), entry(2)])),
    ]);
    let run = |store: &mut PostgresStore, now, full| {
        let mut source = AniDB::with_endpoint(&source.endpoint).unwrap();
        sync(
            &mut source,
            store,
            SyncOptions {
                full,
                restart: false,
            },
            now,
            |_, _| {},
        )
        .unwrap()
        .report
    };
    assert_eq!(run(&mut store, 100, false).changed, 3);
    assert_eq!(run(&mut store, 200, false).fetched, 0);
    let report = run(&mut store, 300, false);
    assert_eq!(report.fetched, 2);
    assert_eq!(report.changed, 3);
    assert_eq!(
        store.get("anime:2").unwrap().unwrap().payload["episodecount"],
        12
    );
    assert!(store.get("anime:3").unwrap().unwrap().deleted);
    assert!(!store.get("anime:4").unwrap().unwrap().deleted);
    assert_eq!(run(&mut store, 400, true).changed, 2);
    assert_eq!(server.join().unwrap(), ["", "\"v1\"", "\"v1\"", ""]);
    assert!(!store.get("anime:1").unwrap().unwrap().deleted);
    assert!(!store.get("anime:2").unwrap().unwrap().deleted);
    for id in 3..=4 {
        assert!(store.get(&format!("anime:{id}")).unwrap().unwrap().deleted);
    }
}

fn interrupt_after_page(source: &mut AniDB, store: &mut PostgresStore, now: i64) {
    let interrupted = catch_unwind(AssertUnwindSafe(|| {
        sync(source, store, SyncOptions::default(), now, |phase, _| {
            if phase == Phase::Committed {
                panic!("interrupt after first page");
            }
        })
    }));
    assert!(interrupted.is_err());
}

#[test]
fn restarting_a_partial_refresh_must_not_reuse_the_previous_snapshot_validator() {
    let db = Database::start();
    let mut store = store(&db);
    let original = archive([entry(1)]);
    let changed = archive([("1.xml".into(), SERIES.into())]);
    let (mut source, server) = serve_versions(vec![
        ("v1", original.clone()),
        ("v2", changed),
        ("v1", original),
    ]);
    refresh(&mut source, &mut store, 100).unwrap();
    interrupt_after_page(&mut source, &mut store, 200);
    assert_eq!(
        store.get("anime:1").unwrap().unwrap().payload["episodecount"],
        2
    );
    let restart = SyncOptions {
        restart: true,
        ..SyncOptions::default()
    };
    sync(&mut source, &mut store, restart, 300, |_, _| {}).unwrap();
    assert_eq!(
        store.get("anime:1").unwrap().unwrap().payload["episodecount"],
        0
    );
    assert_eq!(server.join().unwrap(), ["", "\"v1\"", ""]);
}

#[test]
fn resumed_pages_continue_inside_the_episode_domain_without_refetching() {
    let db = Database::start();
    let mut store = store(&db);
    let anime_count = PAGE_SIZE as u64 - 1;
    let entries = [("1.xml".into(), SERIES.into())]
        .into_iter()
        .chain((2..=anime_count).map(entry));
    let (mut source, server) = serve_versions(vec![("v1", archive(entries))]);
    interrupt_after_page(&mut source, &mut store, 100);
    server.join().unwrap();
    assert_eq!(store.inspect("", 1000, false).unwrap().len(), PAGE_SIZE);
    let mut resumed = AniDB::with_endpoint(&source.endpoint).unwrap();
    let summary = refresh(&mut resumed, &mut store, 200).unwrap();
    assert_eq!(summary.started_at, 100);
    assert_eq!(summary.report.requests, 1);
    assert_eq!(summary.report.changed, anime_count + 7);
    assert_eq!(summary.report.discovered, summary.report.changed);
    assert_eq!(store.children("anime:1", "").unwrap().len(), 7);
}

#[test]
fn invalid_dumps_are_rejected_before_staging() {
    let mismatch = (1..=500)
        .map(entry)
        .chain([("501.xml".into(), SERIES.into())]);
    for bytes in [
        vec![0, 1],
        archive([]),
        archive([("../1.xml".into(), SERIES.into())]),
        archive([("1.xml".into(), "<anime>".into())]),
        archive([("1.xml".into(), SERIES.replace(">2</epno>", ">1</epno>"))]),
        archive([("1.xml".into(), SERIES.replace("id=\"22\"", "id=\"11\""))]),
        archive(mismatch),
    ] {
        assert!(dump::Snapshot::read(Cursor::new(bytes)).is_err());
    }
}
