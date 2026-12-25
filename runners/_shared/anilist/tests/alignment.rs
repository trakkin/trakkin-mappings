use serde_json::json;
use trakkin_mappings_source::{
    projection::alignment,
    registry::install,
    storage::{PostgresStore, with_read_only_observations},
    testing::{Database, publish},
};

#[test]
fn manga_evidence_pages_browse_each_counter_independently() {
    install(&[source_anilist::MANGA]);
    let database = Database::start();
    let url = database.url.as_str();
    let mut store = PostgresStore::connect(url, "co.anilist", &["media"]).unwrap();
    store.begin().unwrap();
    publish(
        &mut store,
        &[(
            "media:42",
            json!({"id":42,"type":"MANGA","status":"FINISHED","chapters":1001,"volumes":3}),
            json!({}),
        )],
    );
    with_read_only_observations(url, |reader| {
        let root = "co.anilist://media/42".parse()?;
        let chapter = "chapter".parse()?;
        let volume = "volume".parse()?;
        let chapters = alignment::page(reader, &root, &chapter, None)?;
        let volumes = alignment::page(reader, &root, &volume, None)?;
        assert!(chapters.complete && volumes.complete);
        assert_eq!(chapters.rows.len(), 1000);
        assert_eq!(volumes.rows.len(), 3);
        assert!(volumes.next.is_none());
        assert!(
            chapters
                .rows
                .iter()
                .all(|row| row.reference.is_none() && row.native_id.is_none())
        );
        let tail = alignment::page(reader, &root, &chapter, chapters.next.as_deref())?;
        assert_eq!(tail.rows.len(), 1);
        assert_eq!(tail.rows[0].coordinates[&chapter], "1001");
        assert_eq!(volumes.rows[2].coordinates[&volume], "3");
        assert!(alignment::page(reader, &root, &"episode".parse()?, None).is_err());
        Ok(())
    })
    .unwrap();
}
