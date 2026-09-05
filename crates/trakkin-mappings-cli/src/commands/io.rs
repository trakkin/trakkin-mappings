use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;

pub(super) fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if path.as_os_str() == "-" {
        io::stdin().take(limit as u64 + 1).read_to_end(&mut bytes)?;
    } else {
        File::open(path)
            .with_context(|| format!("open {}", path.display()))?
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .with_context(|| format!("read {}", path.display()))?;
    }
    ensure!(
        bytes.len() <= limit,
        "{} exceeds the {limit}-byte input limit",
        path.display()
    );
    Ok(bytes)
}

pub(super) fn write_json(value: &impl Serialize) -> Result<()> {
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, value)?;
    writeln!(stdout)?;
    Ok(())
}
