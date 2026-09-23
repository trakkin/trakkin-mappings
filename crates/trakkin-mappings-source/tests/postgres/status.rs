use trakkin_mappings_source::{Mode, SyncOptions};

use super::{Fixture, database, reopen};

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
