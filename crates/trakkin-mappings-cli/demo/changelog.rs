use std::{fs, ops::Range, path::Path, process::Command};

use anyhow::{Result, ensure};
use chrono::{Duration, Utc};
use sqlx::PgPool;
use trakkin_fixtures::{
    Service::{self, AnimeTracker, MediaServer, TvTracker},
    Universe,
};

use super::showcase;

const ENTRIES: [(i64, Service, [i64; 3], bool); 4] = [
    (3, AnimeTracker, [17, 64, 0], false),
    (3, TvTracker, [42, 118, 3], true),
    (1, AnimeTracker, [25, 31, 2], true),
    (1, TvTracker, [8, 95, 1], true),
];

struct Step {
    days_ago: i64,
    message: &'static str,
    withdrawn: Range<u32>,
    shortened: Range<u32>,
    server: bool,
}

pub(super) fn commits(root: &Path, world: &Universe) -> Result<()> {
    let pairs = world.pairs();
    let steps = [
        Step {
            days_ago: 3,
            message: "data(demo): withdraw unverified mappings",
            withdrawn: pairs / 10..pairs / 4,
            shortened: 2..5,
            server: false,
        },
        Step {
            days_ago: 1,
            message: "data(demo): restore verified mappings",
            withdrawn: pairs / 5..pairs / 4,
            shortened: 2..3,
            server: true,
        },
        Step {
            days_ago: 0,
            message: "data(demo): restore the remaining mappings",
            withdrawn: 0..0,
            shortened: 0..0,
            server: true,
        },
    ];
    let path = |other: Service| {
        let mut ids = [TvTracker.id(), other.id()];
        ids.sort_unstable();
        root.join("mappings").join(ids.join("+")).join("00/0.trk")
    };
    showcase::write(root)?;
    let trackers = path(AnimeTracker);
    let server = path(MediaServer);
    let published = fs::read_to_string(&trackers)?;
    let served = fs::read_to_string(&server)?;
    for step in steps {
        let includes = |mapping: &str, ids: &Range<u32>| {
            ids.clone().any(|id| {
                let reference = TvTracker.reference(id).to_string();
                mapping.split_whitespace().any(|word| word == reference)
            })
        };
        let mappings = published
            .split("\n\n")
            .filter(|mapping| !includes(mapping, &step.withdrawn))
            .map(|mapping| {
                if includes(mapping, &step.shortened) {
                    mapping.replace("episode=1..24", "episode=1..12")
                } else {
                    mapping.to_owned()
                }
            })
            .collect::<Vec<_>>();
        fs::write(&trackers, mappings.join("\n\n"))?;
        fs::write(&server, if step.server { served.as_str() } else { "" })?;
        let date = (Utc::now() - Duration::days(step.days_ago)).to_rfc3339();
        for args in [
            &["add", "--all"][..],
            &["commit", "--quiet", "--message", step.message],
            &["update-server-info"],
        ] {
            let status = Command::new("git")
                .current_dir(root)
                .env("GIT_AUTHOR_DATE", &date)
                .env("GIT_COMMITTER_DATE", &date)
                .args(args)
                .status()?;
            ensure!(status.success(), "git {} failed", args[0]);
        }
    }
    Ok(())
}

pub(super) async fn entries(pool: &PgPool) -> Result<()> {
    for (days_ago, service, [added, updated, removed], complete) in ENTRIES {
        sqlx::query(
            "INSERT INTO changelog.entry (day, source, added, updated, removed, complete)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind((Utc::now() - Duration::days(days_ago)).date_naive())
        .bind(service.id())
        .bind(added)
        .bind(updated)
        .bind(removed)
        .bind(complete)
        .execute(pool)
        .await?;
    }
    Ok(())
}
