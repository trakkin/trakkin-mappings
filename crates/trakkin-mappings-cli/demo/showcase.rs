use std::{fs, path::Path};

use anyhow::{Context, Result};
use trakkin_fixtures::Service::{AnimeTracker, MediaServer, TvTracker};
use trakkin_mappings_language::parse;

/// Adds the mappings of the entries with parts at several levels, which the shared corpus lacks.
pub(super) fn write(root: &Path) -> Result<()> {
    let manifest = root.join("manifest.toml");
    let mut rules = fs::read_to_string(&manifest)?;
    for (service, dimensions, mappings) in [
        (
            AnimeTracker,
            "'episode'",
            include_str!("showcase/anime-tracker.trk"),
        ),
        (
            MediaServer,
            "'volume', 'disc', 'episode'",
            include_str!("showcase/media-server.trk"),
        ),
        (TvTracker, "'order', 'season', 'episode'", ""),
    ] {
        let table = format!("[namespaces.\"{}\".references]\n", service.id());
        let at = rules.find(&table).context("Missing demo namespace")? + table.len();
        let rule = format!("'series/2[0-9]{{7}}' = {{ episode = [{dimensions}] }}\n");
        rules.insert_str(at, &rule);
        if !mappings.is_empty() {
            let folder = format!("{}+{}", service.id(), TvTracker.id());
            let shard = root.join("mappings").join(folder).join("ff/f.trk");
            fs::create_dir_all(shard.parent().context("Missing shard folder")?)?;
            let mut records = parse(mappings)?.into_records();
            records.sort_by_cached_key(|record| record.assertion_id());
            let records = records.iter().map(|record| record.format());
            fs::write(shard, records.collect::<Vec<_>>().join("\n"))?;
        }
    }
    fs::write(manifest, rules)?;
    Ok(())
}
