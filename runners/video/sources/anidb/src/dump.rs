use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufRead, BufReader, BufWriter, Read, Seek, Write},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use trakkin_mappings_source::{
    Mode, content_hash,
    inventory::{DurableInventory, InventoryEntry, InventoryStage, MissingRecords},
    storage::Entry,
};
use zip::ZipArchive;

use crate::{
    ANIME, DEFINITION, anime,
    placements::{Conflicts, Placements},
};

const MAX_ENTRIES: usize = 100_000;
const MAX_XML_BYTES: u64 = 8 * 1024 * 1024;
const MAX_EXPANDED_BYTES: u64 = 1536 * 1024 * 1024;
const MAX_DROP_PERCENT: usize = 10;

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(super) struct Counts {
    anime: usize,
    episodes: usize,
}

pub(super) struct Snapshot {
    records: File,
    conflicts: Conflicts,
    pub counts: Counts,
}

fn validate_removals(
    previous: Option<Counts>,
    domain: &str,
    live: usize,
    missing: usize,
) -> Result<()> {
    let baseline = match (previous, domain) {
        (Some(counts), "anime") => counts.anime,
        (Some(counts), "episode") => counts.episodes,
        _ => live,
    };
    let retained = live
        .checked_sub(missing)
        .context("Invalid AniDB inventory counts")?;
    let allowed = (baseline.saturating_mul(MAX_DROP_PERCENT) / 100).max(1);
    ensure!(
        baseline.saturating_sub(retained) <= allowed,
        "Refusing suspicious AniDB {domain} catalogue shrinkage: retained {retained} of {baseline} records"
    );
    Ok(())
}

impl Snapshot {
    pub fn read(input: impl Read + Seek) -> Result<Self> {
        let mut archive = ZipArchive::new(input).context("Open AniDB dump")?;
        ensure!(!archive.is_empty(), "Empty AniDB dump");
        ensure!(archive.len() <= MAX_ENTRIES, "Too many AniDB dump entries");
        ensure!(
            !archive.has_duplicate_names(),
            "Duplicate AniDB dump entries"
        );

        let mut remaining = MAX_EXPANDED_BYTES;
        let mut xml = String::new();
        let mut anime_ids = BTreeSet::new();
        let mut placements = Placements::default();
        let mut records = BufWriter::new(tempfile::tempfile()?);
        for index in 0..archive.len() {
            let file = archive.by_index(index)?;
            let name = file.name()?.into_owned();
            let id = name
                .strip_suffix(".xml")
                .context("Expected an AniDB XML file")?;
            DEFINITION
                .key(ANIME.root, id)
                .with_context(|| format!("Invalid AniDB filename {name}"))?;
            let size = file.size();
            ensure!(
                file.is_file() && size <= MAX_XML_BYTES,
                "Invalid AniDB file {name}"
            );
            remaining = remaining
                .checked_sub(size)
                .context("AniDB dump exceeds its expanded byte limit")?;
            xml.clear();
            file.take(size + 1)
                .read_to_string(&mut xml)
                .with_context(|| format!("Read {name}"))?;
            ensure!(xml.len() as u64 == size, "AniDB size mismatch for {name}");
            let document = anime::document(&xml).with_context(|| format!("Decode {name}"))?;
            let anime = anime::parse(&document, id).with_context(|| format!("Parse {name}"))?;
            anime_ids.insert(anime.id);
            placements.observe(&anime)?;
            serde_json::to_writer(&mut records, &anime)?;
            records.write_all(b"\n")?;
        }
        records.rewind()?;
        let counts = Counts {
            anime: anime_ids.len(),
            episodes: placements.len(),
        };
        Ok(Self {
            records: records.into_inner()?,
            conflicts: placements.resolve(),
            counts,
        })
    }

    pub fn stage(
        self,
        inventory: &mut dyn DurableInventory,
        mode: Mode,
        previous: Option<Counts>,
    ) -> Result<()> {
        let mut input = BufReader::new(self.records);
        let mut line = String::new();
        let mut read_records = || -> Result<Vec<InventoryEntry>> {
            line.clear();
            input.read_line(&mut line)?;
            let anime = serde_json::from_str(&line).context("Read staged AniDB anime")?;
            self.conflicts.records(anime)
        };
        let mut entries = (0..self.counts.anime)
            .flat_map(|_| match read_records() {
                Ok(records) => records.into_iter().map(Ok).collect(),
                Err(error) => vec![Err(error)],
            })
            .chain(self.conflicts.unresolved().map(Ok));
        inventory.stage(InventoryStage {
            domains: ANIME.domains,
            entries: &mut entries,
            should_acquire: &|entry, local| acquisition_reason(mode, entry, local),
            missing: MissingRecords::Reconcile(&|domain, live, missing| {
                validate_removals(previous, domain, live, missing)
            }),
        })
    }
}

fn acquisition_reason(
    mode: Mode,
    entry: &InventoryEntry,
    local: Option<&Entry>,
) -> Result<Option<&'static str>> {
    if mode == Mode::Full {
        return Ok(Some("catalogue"));
    }
    let Some(local) = local.filter(|row| !row.deleted) else {
        return Ok(Some("new_record"));
    };
    let payload = entry
        .inline_payload
        .as_ref()
        .context("Missing AniDB payload")?;
    Ok((local.hash != content_hash(payload)?).then_some("dump_changed"))
}
