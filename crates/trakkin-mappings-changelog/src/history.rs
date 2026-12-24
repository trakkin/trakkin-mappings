use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDate};
use trakkin_mappings_corpus::{Location, SHARD_LIMITS, cache_directory};
use trakkin_mappings_language::{NativeRef, Record, parse_with_limits};

use crate::Change;

#[derive(Clone)]
pub struct History {
    path: PathBuf,
}

#[derive(Default)]
pub struct Mapping {
    before: BTreeMap<String, Record>,
    after: BTreeMap<String, Record>,
}

#[derive(Default)]
pub(crate) struct Shard {
    before: Vec<String>,
    after: Vec<String>,
}

impl History {
    pub fn open(location: &Location) -> Result<Self> {
        let path = if location.is_remote() {
            cache_directory()?
        } else {
            location.repository().into()
        };
        Ok(Self { path })
    }

    pub(crate) fn contains(&self, base: &str, target: &str) -> Result<bool> {
        Ok(self
            .git(&["merge-base", "--is-ancestor", base, target])
            .stderr(Stdio::null())
            .status()?
            .success())
    }

    pub(crate) fn days(
        &self,
        base: Option<&str>,
        target: &str,
        first: Option<NaiveDate>,
    ) -> Result<BTreeMap<NaiveDate, String>> {
        let excluded = base.map(|base| format!("^{base}"));
        let mut args = vec!["rev-list", "--first-parent", "--reverse", "--timestamp"];
        args.push(target);
        args.extend(excluded.as_deref());
        let mut days = BTreeMap::new();
        let mut latest = first.unwrap_or_default();
        for line in String::from_utf8(self.run(&args, &[])?)?.lines() {
            let (timestamp, commit) = line.split_once(' ').context("Malformed Git commit")?;
            let committed = DateTime::from_timestamp(timestamp.parse()?, 0)
                .context("Invalid Git commit date")?;
            latest = latest.max(committed.date_naive());
            days.insert(latest, commit.to_owned());
        }
        Ok(days)
    }

    pub(crate) fn changed(
        &self,
        base: Option<&str>,
        target: &str,
    ) -> Result<BTreeMap<(String, String), Shard>> {
        let empty;
        let base = match base {
            Some(base) => base,
            None => {
                let tree = self.run(&["hash-object", "-t", "tree", "--stdin"], &[])?;
                empty = String::from_utf8(tree)?;
                empty.trim_end()
            }
        };
        let args = ["diff-tree", "-r", "-z", "--no-renames", base, target, "--"];
        let output = String::from_utf8(self.run(&args, &[])?)?;
        let mut fields = output.split_terminator('\0');
        let mut shards = BTreeMap::<_, Shard>::new();
        while let (Some(info), Some(path)) = (fields.next(), fields.next()) {
            let [_, _, before, after, _] = info.split(' ').collect::<Vec<_>>()[..] else {
                anyhow::bail!("Malformed Git change: {info}");
            };
            let Some(key) = locate(path) else {
                continue;
            };
            let shard = shards.entry(key).or_default();
            for (blob, blobs) in [(before, &mut shard.before), (after, &mut shard.after)] {
                if blob.bytes().any(|byte| byte != b'0') {
                    blobs.push(blob.to_owned());
                }
            }
        }
        Ok(shards)
    }

    pub(crate) fn read(&self, shards: &[&Shard]) -> Result<Vec<Vec<Mapping>>> {
        let blobs = shards
            .iter()
            .flat_map(|shard| shard.before.iter().chain(&shard.after))
            .map(|blob| format!("{blob}\n"))
            .collect::<String>();
        let output = self.run(&["cat-file", "--batch"], blobs.as_bytes())?;
        let mut rest = output.as_slice();
        shards
            .iter()
            .map(|shard| {
                let mut mappings = BTreeMap::<Vec<NativeRef>, Mapping>::new();
                for _ in &shard.before {
                    for record in records(&mut rest)? {
                        let mapping = mappings.entry(roots(&record)).or_default();
                        mapping.before.insert(record.canonical_statement(), record);
                    }
                }
                for _ in &shard.after {
                    for record in records(&mut rest)? {
                        let mapping = mappings.entry(roots(&record)).or_default();
                        mapping.after.insert(record.canonical_statement(), record);
                    }
                }
                Ok(mappings.into_values().collect())
            })
            .collect()
    }

    fn git(&self, args: &[&str]) -> Command {
        let mut command = Command::new("git");
        command
            .current_dir(&self.path)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(args)
            .stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
        let mut child = self
            .git(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().context("Missing Git input")?;
        let mut stdout = child.stdout.take().context("Missing Git output")?;
        let mut output = Vec::new();
        std::thread::scope(|scope| {
            let writer = scope.spawn(move || stdin.write_all(input));
            stdout.read_to_end(&mut output)?;
            writer.join().expect("Git input")
        })?;
        ensure!(child.wait()?.success(), "git {} failed", args[0]);
        Ok(output)
    }
}

impl Mapping {
    pub fn change(&self) -> Option<Change> {
        if self.before.is_empty() {
            Some(Change::Added)
        } else if self.after.is_empty() {
            Some(Change::Removed)
        } else if self.before.keys().eq(self.after.keys()) {
            None
        } else {
            Some(Change::Updated)
        }
    }

    pub fn before(&self) -> impl Iterator<Item = &Record> {
        self.before.values()
    }

    pub fn after(&self) -> impl Iterator<Item = &Record> {
        self.after.values()
    }

    pub fn added(&self) -> impl Iterator<Item = &Record> {
        missing(&self.after, &self.before)
    }

    pub fn removed(&self) -> impl Iterator<Item = &Record> {
        missing(&self.before, &self.after)
    }
}

fn missing<'a>(
    records: &'a BTreeMap<String, Record>,
    others: &'a BTreeMap<String, Record>,
) -> impl Iterator<Item = &'a Record> {
    records
        .iter()
        .filter(|(statement, _)| !others.contains_key(*statement))
        .map(|(_, record)| record)
}

fn locate(path: &str) -> Option<(String, String)> {
    let mut parts = path.strip_suffix(".trk")?.rsplitn(4, '/');
    let leaf = parts.next()?;
    let directory = parts.next()?;
    let sources = parts.next()?;
    Some((
        sources.to_owned(),
        format!("{directory}/{}", leaf.get(..1)?),
    ))
}

fn records(rest: &mut &[u8]) -> Result<Vec<Record>> {
    let end = rest
        .iter()
        .position(|byte| *byte == b'\n')
        .context("Incomplete Git object")?;
    let header = std::str::from_utf8(&rest[..end])?;
    let (_, size) = header
        .split_once(" blob ")
        .with_context(|| format!("Unexpected Git object: {header}"))?;
    let end = end + 1 + size.parse::<usize>()?;
    let text = rest
        .get(header.len() + 1..end)
        .context("Incomplete Git object")?;
    let records = parse_with_limits(std::str::from_utf8(text)?, SHARD_LIMITS)?.into_records();
    *rest = &rest[end + 1..];
    Ok(records)
}

fn roots(record: &Record) -> Vec<NativeRef> {
    record
        .statement()
        .selections()
        .map(|selection| selection.root.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
