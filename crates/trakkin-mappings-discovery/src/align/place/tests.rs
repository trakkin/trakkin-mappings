use trakkin_mappings_source::projection::{
    DimensionRole, Shape, Structure, TargetDescriptor, Unit, UnitDetails,
};

use super::{
    fit::align,
    runs::place_runs,
    segments::{fit_segment, place_segments},
    *,
};
use crate::{
    align::evidence::{Evidence, View},
    catalog::Catalog,
    testing::item,
};

#[test]
fn alignment_prefers_regular_units_and_uses_unit_evidence() {
    let unit = |at: &[(&str, &str)], date: Option<&str>, runtime: u64, title: &str| Unit {
        at: at
            .iter()
            .map(|(name, value)| (name.parse().unwrap(), (*value).to_owned()))
            .collect(),
        reference: None,
        native_id: None,
        details: UnitDetails {
            titles: vec![title.into()],
            date: date.map(str::to_owned),
            duration_seconds: Some(runtime),
        },
    };
    let run = |runtime, dated: bool| {
        [
            ("1", "2025-01-01", "The Beginning"),
            ("2", "2025-01-08", "The Journey"),
        ]
        .map(|(episode, date, title)| {
            unit(
                &[("episode", episode)],
                dated.then_some(date),
                runtime,
                title,
            )
        })
    };
    let timeline = [
        ("0", "1", "2025-01-01", "Recap Special"),
        ("0", "2", "2025-01-08", "Another Special"),
        ("1", "1", "2025-01-01", "The Beginning"),
        ("1", "2", "2025-01-08", "The Journey"),
    ]
    .map(|(season, episode, date, title)| {
        unit(
            &[("season", season), ("episode", episode)],
            Some(date),
            1800,
            title,
        )
    });
    let descriptor = |extras: &'static [(&'static str, &'static str)]| TargetDescriptor {
        dimensions: &[],
        comparable: true,
        extras,
    };
    let units = timeline.iter().collect::<Vec<_>>();
    let view = View::new(units.clone(), &descriptor(&[("season", "0")]));
    let plain = View::new(units, &descriptor(&[]));
    let anchor = chrono::NaiveDate::from_ymd_opt(2025, 1, 1);
    let evidence = |runtime, dated, anchor| {
        let units = run(runtime, dated);
        let refs = units.iter().collect::<Vec<_>>();
        Evidence::new(&refs, &[], anchor, &[])
    };
    let windows = align(&[evidence(1380, false, anchor)], &view, false, 7, false)
        .unwrap()
        .windows;
    assert_eq!(windows.first(), Some(&(2..4)));
    let windows = align(&[evidence(1380, false, anchor)], &plain, false, 7, false)
        .unwrap()
        .windows;
    assert_eq!(windows.first(), Some(&(2..4)));
    let windows = align(&[evidence(1380, false, None)], &plain, false, 7, false)
        .unwrap()
        .windows;
    assert_eq!(windows.first(), Some(&(2..4)));
    assert!(align(&[evidence(1380, false, None)], &plain, false, 7, true).is_none());
    assert!(align(&[evidence(180, false, anchor)], &view, false, 7, false).is_none());
    let special = [unit(&[("episode", "1")], None, 1800, "Untitled")];
    let special = Evidence::new(&special.iter().collect::<Vec<_>>(), &[], anchor, &[]);
    let fit = align(&[special], &view, false, 7, false).unwrap();
    assert!(fit.close);
    let late = [unit(&[("episode", "1")], None, 1800, "Untitled")];
    let late = Evidence::new(
        &late.iter().collect::<Vec<_>>(),
        &[],
        chrono::NaiveDate::from_ymd_opt(2025, 1, 6),
        &[],
    );
    let late = align(&[late], &view, false, 7, false).unwrap();
    assert!(!late.close);
    assert_eq!(fit.windows.first(), Some(&(0..1)));
}

#[test]
fn segments_fit_runs_whose_first_dates_disagree() {
    let unit = |season: &str, episode: usize, date: &str| Unit {
        at: [
            ("season", season.to_owned()),
            ("episode", episode.to_string()),
        ]
        .into_iter()
        .map(|(name, value)| (name.parse().unwrap(), value))
        .collect(),
        reference: None,
        native_id: None,
        details: UnitDetails {
            titles: vec![],
            date: Some(date.into()),
            duration_seconds: None,
        },
    };
    let mut timeline = vec![unit("0", 1, "2020-01-01"), unit("0", 2, "2020-01-08")];
    timeline.extend((1..=3).map(|episode| unit("1", episode, "2020-04-01")));
    timeline.extend((1..=2).map(|episode| unit("2", episode, "2021-04-01")));
    timeline.extend((1..=2).map(|episode| unit("3", episode, "2022-04-01")));
    let descriptor = TargetDescriptor {
        dimensions: &[],
        comparable: true,
        extras: &[("season", "0")],
    };
    let view = View::new(timeline.iter().collect(), &descriptor);
    let segments = ["season".parse().unwrap()];
    let run = |episodes: usize, anchor: Option<(i32, u32, u32)>| {
        let units = (1..=episodes)
            .map(|episode| unit("", episode, "2020-04-01"))
            .map(|mut unit| {
                unit.details.date = None;
                unit
            })
            .collect::<Vec<_>>();
        let refs = units.iter().collect::<Vec<_>>();
        Evidence::new(
            &refs,
            &[],
            anchor.and_then(|(y, m, d)| chrono::NaiveDate::from_ymd_opt(y, m, d)),
            &[],
        )
    };
    assert_eq!(
        fit_segment(&run(3, Some((2020, 3, 2))), &view, &segments),
        Some(2..5)
    );
    assert_eq!(fit_segment(&run(3, None), &view, &segments), Some(2..5));
    assert_eq!(fit_segment(&run(2, None), &view, &segments), None);
    assert_eq!(
        fit_segment(&run(2, Some((2022, 3, 1))), &view, &segments),
        Some(7..9)
    );
    assert_eq!(
        fit_segment(&run(3, Some((2021, 3, 1))), &view, &segments),
        None
    );
}

#[test]
fn equivalent_containers_with_matching_layouts_fit_segment_by_segment() {
    trakkin_mappings_source::testing::fixture::install();
    let unit = |at: &[(&str, &str)], date: Option<&str>| Unit {
        at: at
            .iter()
            .map(|(name, value)| (name.parse().unwrap(), (*value).to_owned()))
            .collect(),
        reference: None,
        native_id: None,
        details: UnitDetails {
            titles: Vec::new(),
            date: date.map(str::to_owned),
            duration_seconds: None,
        },
    };
    let ordered = |seasons: &[usize]| Structure {
        root: "example.left://item/1".parse().unwrap(),
        target: "episode".parse().unwrap(),
        complete: true,
        units: seasons
            .iter()
            .enumerate()
            .flat_map(|(season, &count)| {
                (1..=count).map(move |episode| {
                    unit(
                        &[
                            ("season", &(season + 1).to_string()),
                            ("episode", &episode.to_string()),
                        ],
                        Some("1997-12-20"),
                    )
                })
            })
            .collect(),
    };
    let plain = Structure {
        root: "example.right://item/1".parse().unwrap(),
        target: "episode".parse().unwrap(),
        complete: true,
        units: (1..=3)
            .map(|episode| {
                unit(
                    &[("season", "1"), ("episode", &episode.to_string())],
                    Some("1997-01-01"),
                )
            })
            .chain([unit(&[("season", "0"), ("episode", "1")], None)])
            .collect(),
    };
    let mut left = item("example.left://item/1", Shape::Container, Some(3));
    left.kind = "series".into();
    let mut right = item("example.right://item/1", Shape::Container, Some(4));
    right.kind = "series".into();
    let catalog = Catalog::new(vec![left, right]);
    let job = Job {
        work: Work::Segments { left: 0 },
        container: 1,
        target: "episode".parse().unwrap(),
        tolerance: 1,
        origin: 0,
        related: false,
    };
    let descriptor = target_descriptor(&catalog.rows[1].reference, "series", "episode").unwrap();
    let fitted = place_segments(
        &job,
        &descriptor,
        &plain,
        &ordered(&[3]),
        &catalog,
        0,
        &Levels::default(),
    );
    assert_eq!(fitted.outcome, Outcome::Fitted);
    assert!(fitted.segments.iter().all(|segment| segment.fitted));
    assert_eq!(
        fitted
            .segments
            .iter()
            .map(|segment| (segment.left.clone().unwrap(), segment.right.clone()))
            .collect::<Vec<_>>(),
        [(
            "\"example.left://item/1\" :: episode(episode=1..3, season=\"1\")".to_owned(),
            "\"example.right://item/1\" :: episode(episode=1..3, season=\"1\")".to_owned()
        )]
    );
    let different = place_segments(
        &job,
        &descriptor,
        &plain,
        &ordered(&[2, 1]),
        &catalog,
        0,
        &Levels::default(),
    );
    assert_eq!(different.outcome, Outcome::Unaligned);
}

#[test]
fn runs_spanning_a_day_of_releases_start_at_its_first_unit() {
    let unit = |episode: usize, date: Option<&str>| Unit {
        at: [("episode".parse().unwrap(), episode.to_string())]
            .into_iter()
            .collect(),
        reference: None,
        native_id: None,
        details: UnitDetails {
            titles: vec![],
            date: date.map(str::to_owned),
            duration_seconds: None,
        },
    };
    let timeline = [
        "2025-01-01",
        "2025-01-01",
        "2025-01-08",
        "2025-01-08",
        "2025-01-15",
        "2025-01-22",
    ]
    .iter()
    .enumerate()
    .map(|(index, date)| unit(index + 1, Some(date)))
    .collect::<Vec<_>>();
    let descriptor = TargetDescriptor {
        dimensions: &[],
        comparable: true,
        extras: &[],
    };
    let view = View::new(timeline.iter().collect(), &descriptor);
    let run = |episodes: usize, anchor: &str| {
        let units = (1..=episodes)
            .map(|episode| unit(episode, None))
            .collect::<Vec<_>>();
        let refs = units.iter().collect::<Vec<_>>();
        Evidence::new(&refs, &[], anchor.parse().ok(), &[])
    };
    let window = |episodes, anchor| {
        align(&[run(episodes, anchor)], &view, false, 7, false).map(|fit| fit.windows[0].clone())
    };
    assert_eq!(window(3, "2025-01-01"), Some(0..3));
    assert_eq!(window(2, "2025-01-08"), Some(2..4));
    assert_eq!(window(1, "2025-01-22"), Some(5..6));
    assert_eq!(window(1, "2025-01-01"), None);
    assert_eq!(window(1, "2025-01-08"), None);
}

#[test]
fn placements_state_each_thing_whose_regular_units_they_account_for() {
    trakkin_mappings_source::testing::fixture::install();
    let unit = |at: &[(&str, &str)], date: Option<&str>, reference: Option<String>| Unit {
        at: at
            .iter()
            .map(|(name, value)| (name.parse().unwrap(), (*value).to_owned()))
            .collect(),
        reference: reference.map(|reference| reference.parse().unwrap()),
        native_id: None,
        details: UnitDetails {
            titles: Vec::new(),
            date: date.map(str::to_owned),
            duration_seconds: None,
        },
    };
    let episodes = |first: bool| {
        let mut episodes = vec![("0", "1", "2020-06-01", 0)];
        if first {
            episodes.extend([("1", "1", "2024-01-01", 1), ("1", "2", "2024-01-08", 2)]);
        }
        episodes.extend([
            ("2", "1", "2025-01-01", 3),
            ("2", "2", "2025-01-08", 4),
            ("2", "3", "2025-01-15", 5),
            ("2", "4", "2025-01-22", 6),
        ]);
        episodes
    };
    let root = "example.left://item/1";
    let series = |first: bool| {
        let units = episodes(first)
            .into_iter()
            .map(|(season, episode, date, id)| {
                unit(
                    &[("season", season), ("episode", episode)],
                    Some(date),
                    Some(format!("example.left://episode/{id}")),
                )
            });
        Structure {
            root: root.parse().unwrap(),
            target: "episode".parse().unwrap(),
            complete: true,
            units: units.collect(),
        }
    };
    let seasons = |first: bool| Structure {
        root: root.parse().unwrap(),
        target: "season".parse().unwrap(),
        complete: true,
        units: ["0", "1", "2"]
            .iter()
            .filter(|season| first || **season != "1")
            .map(|season| unit(&[("season", season)], None, None))
            .collect(),
    };
    let descriptor = target_descriptor(&root.parse().unwrap(), "series", "episode").unwrap();
    let show = item("a://show/1", Shape::Run, Some(4));
    let run = |complete| Structure {
        root: show.reference.clone(),
        target: "episode".parse().unwrap(),
        complete,
        units: (1..=4)
            .map(|episode| unit(&[("episode", &episode.to_string())], None, None))
            .collect(),
    };
    let job = Job {
        work: Work::Run {
            run: 0,
            pooled: Vec::new(),
        },
        container: 1,
        target: "episode".parse().unwrap(),
        tolerance: 7,
        origin: 0,
        related: false,
    };
    let identities = |first: bool, complete: bool| {
        let levels = Levels {
            left: Some(Level {
                descriptor: TargetDescriptor {
                    dimensions: &[("episode", DimensionRole::Ordinal)],
                    comparable: true,
                    extras: &[],
                },
                coarse: Vec::new(),
            }),
            right: Some(Level {
                descriptor,
                coarse: vec![seasons(first)],
            }),
        };
        let placement = place_runs(
            &job,
            &descriptor,
            &series(first),
            &[run(complete)],
            &[Vec::new()],
            &[&show],
            &levels,
        );
        let [segment] = placement.segments.as_slice() else {
            panic!("one segment");
        };
        segment
            .identities
            .iter()
            .map(|identity| format!("{} <=> {}", identity.left, identity.right))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        identities(true, true),
        ["\"a://show/1\" <=> \"example.left://item/1\" :: season(season=2)"]
    );
    assert_eq!(
        identities(false, true),
        ["\"a://show/1\" <=> \"example.left://item/1\""]
    );
    assert!(identities(true, false).is_empty());
    let mut special = item("a://special/1", Shape::Run, Some(1));
    special.first_date = "2020-06-01".parse().ok();
    let levels = Levels {
        left: Some(Level {
            descriptor: TargetDescriptor {
                dimensions: &[("episode", DimensionRole::Ordinal)],
                comparable: true,
                extras: &[],
            },
            coarse: Vec::new(),
        }),
        right: Some(Level {
            descriptor,
            coarse: vec![seasons(true)],
        }),
    };
    let placement = place_runs(
        &job,
        &descriptor,
        &series(true),
        &[Structure {
            root: special.reference.clone(),
            target: "episode".parse().unwrap(),
            complete: true,
            units: vec![unit(&[("episode", "1")], None, None)],
        }],
        &[Vec::new()],
        &[&special],
        &levels,
    );
    assert_eq!(
        placement.segments[0]
            .identities
            .iter()
            .map(|identity| format!("{} <=> {}", identity.left, identity.right))
            .collect::<Vec<_>>(),
        ["\"a://special/1\" <=> \"example.left://item/1\" :: episode(episode=1, season=\"0\")"]
    );
}
