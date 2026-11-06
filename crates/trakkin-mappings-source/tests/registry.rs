use trakkin_mappings_source::{
    registry::{Definitions, definition, registered},
    testing::fixture::{SOURCES, source},
};

#[test]
fn projection_identity_is_scoped_to_the_source_variant_domains_and_revision() {
    let mut definition = source("example.left");
    let fingerprint = definition.fingerprint();
    definition.domains = &["part", "item"];
    assert_eq!(definition.fingerprint(), fingerprint);
    definition.domains = &["item"];
    assert_ne!(definition.fingerprint(), fingerprint);
    assert_ne!(source("example.right").fingerprint(), fingerprint);
    let mut variant = source("example.left");
    variant.projection_id = "alternate";
    assert_ne!(variant.fingerprint(), fingerprint);
    let mut revised = source("example.left");
    revised.projection_revision += 1;
    assert_ne!(revised.fingerprint(), fingerprint);
}

#[test]
fn independent_definitions_do_not_leak_into_another_run() {
    let chosen = Definitions::new(Some("left"), &SOURCES[..1]).unwrap();
    let other = Definitions::new(Some("right"), &SOURCES[1..]).unwrap();
    chosen.run(|| {
        assert_eq!(registered().len(), 1);
        other.run(|| {
            assert!(definition(SOURCES[0].namespace).is_none());
            assert!(definition(SOURCES[1].namespace).is_some());
        });
        assert!(definition(SOURCES[0].namespace).is_some());
        assert!(definition(SOURCES[1].namespace).is_none());
    });
    assert!(registered().is_empty());
}
