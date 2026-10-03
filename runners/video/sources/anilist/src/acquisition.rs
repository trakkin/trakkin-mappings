use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use trakkin_mappings_source::{Discovered, FetchRequest, Mode, Page};

use crate::{AniList, CatalogueCursor, IDS_PER_PAGE, media_id};

const CATALOGUE_ID_WINDOW: u64 = 5_000;

impl AniList {
    fn catalogue(&mut self, cursor: &CatalogueCursor) -> Result<Page> {
        ensure!(
            cursor.after <= i32::MAX as u64
                && cursor.through > cursor.after
                && cursor.through <= i32::MAX as u64,
            "Invalid AniList catalogue cursor"
        );
        let end = (cursor.after + CATALOGUE_ID_WINDOW).min(cursor.through);
        let ids: Vec<_> = (cursor.after + 1..=end).collect();
        let records = self.media_page(&ids)?;
        let after = if records.len() == IDS_PER_PAGE {
            *records.last_key_value().unwrap().0
        } else {
            end
        };
        self.checkpoint.after = self.checkpoint.after.max(after);
        let changes = records
            .into_iter()
            .map(|(id, payload)| Discovered::observe(format!("media:{id}"), payload))
            .collect();
        let next = (after < cursor.through).then_some(CatalogueCursor {
            after,
            through: cursor.through,
        });
        Ok(Page {
            changes,
            next: next.map(serde_json::to_value).transpose()?,
            ..Page::default()
        })
    }

    pub(super) fn catalogue_page(&mut self, mode: Mode, cursor: &Value) -> Result<Page> {
        let cursor = if cursor.is_null() {
            let after = match mode {
                Mode::Full => 0,
                Mode::Incremental => self.checkpoint.after,
            };
            let through = self.latest_id()?;
            if through <= after {
                return Ok(Page::default());
            }
            CatalogueCursor { after, through }
        } else {
            serde_json::from_value(cursor.clone()).context("Invalid AniList catalogue cursor")?
        };
        self.catalogue(&cursor)
    }

    pub(super) fn fetch_media(&mut self, requests: &[FetchRequest]) -> Result<Vec<Option<Value>>> {
        let ids = requests
            .iter()
            .map(|request| media_id(&request.key))
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            ids.iter().copied().collect::<BTreeSet<_>>().len() == ids.len(),
            "Duplicate AniList fetch key"
        );
        let mut fetched = BTreeMap::new();
        for chunk in ids.chunks(IDS_PER_PAGE) {
            let mut page = self.media_page(chunk)?;
            for media_id in chunk {
                let record = if let Some(record) = page.remove(media_id) {
                    Some(record)
                } else {
                    self.fetch_record(*media_id)?
                };
                if let Some(record) = record {
                    fetched.insert(*media_id, record);
                }
            }
        }
        Ok(ids.into_iter().map(|id| fetched.remove(&id)).collect())
    }
}
