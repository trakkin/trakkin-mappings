use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use trakkin_mappings_source::{Discovered, FetchRequest, ObservedRecord, Page, RefreshPolicy};

use crate::{AniList, CatalogueCursor, IDS_PER_PAGE, Media, RollingCursor, RollingState, media_id};

const CATALOGUE_ID_WINDOW: u64 = 5_000;
const MAX_ROLLING_IDS_PER_DAY: u64 = 50_000;
const ROLLING_INTERVAL: i64 = 86_400;

impl AniList {
    pub(super) fn changes(&mut self, watermark: i64, cursor: &Value, until: i64) -> Result<Page> {
        ensure!(
            watermark >= 0 && until >= watermark && until < i32::MAX as i64,
            "Invalid AniList sync time window"
        );
        if !cursor.is_null() {
            if cursor.get("rolling").is_some() {
                let cursor: RollingCursor = serde_json::from_value(cursor.clone())
                    .context("Invalid AniList rolling cursor")?;
                return self.rolling_page(cursor.rolling, until);
            }
            let cursor = serde_json::from_value(cursor.clone())
                .context("Invalid AniList catalogue cursor")?;
            let mut page = self.catalogue(&cursor)?;
            if page.next.is_none() {
                page.next = self.begin_rolling(watermark, until);
            }
            return Ok(page);
        }
        let cursor = CatalogueCursor {
            after: self.checkpoint.after,
            through: self.latest_id()?,
        };
        let changes = match self.media {
            Media::Anime => self.airing_changes(watermark, until, cursor.after)?,
            Media::Manga => Vec::new(),
        };
        Ok(Page {
            changes,
            next: if cursor.after < cursor.through {
                Some(serde_json::to_value(cursor)?)
            } else {
                self.begin_rolling(watermark, until)
            },
            ..Page::default()
        })
    }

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
        let changes = self
            .observe_media(records)
            .into_iter()
            .map(|(id, record)| Discovered::observed(format!("media:{id}"), record))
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

    fn begin_rolling(&self, watermark: i64, until: i64) -> Option<Value> {
        let (after, completed_at) = self
            .checkpoint
            .rolling
            .as_ref()
            .map_or((0, watermark), |state| (state.after, state.completed_at));
        let after = if after >= self.checkpoint.after {
            0
        } else {
            after
        };
        let page = IDS_PER_PAGE as u64;
        let daily = (self
            .checkpoint
            .after
            .div_ceil(self.reconciliation_days)
            .div_ceil(page)
            * page)
            .clamp(page, MAX_ROLLING_IDS_PER_DAY);
        let through = (after + daily).min(self.checkpoint.after);
        (through > after && until.saturating_sub(completed_at) >= ROLLING_INTERVAL).then(|| {
            json!(RollingCursor {
                rolling: CatalogueCursor { after, through }
            })
        })
    }

    fn rolling_page(&mut self, cursor: CatalogueCursor, until: i64) -> Result<Page> {
        ensure!(
            cursor.after < cursor.through
                && cursor.through <= self.checkpoint.after
                && cursor.through - cursor.after <= MAX_ROLLING_IDS_PER_DAY,
            "Invalid AniList rolling cursor"
        );
        let after = (cursor.after + IDS_PER_PAGE as u64).min(cursor.through);
        let ids: Vec<_> = (cursor.after + 1..=after).collect();
        let records = self.media_page(&ids)?;
        let mut records = self.observe_media(records);
        let changes = ids
            .into_iter()
            .map(|id| {
                let key = format!("media:{id}");
                let mut change = match records.remove(&id) {
                    Some(record) => Discovered::observed(key, record),
                    None => Discovered::confirm_absent(key, true),
                };
                change.reason = Some("catalogue_reconciliation".into());
                change.verification = true;
                change
            })
            .collect();
        let next = if after < cursor.through {
            Some(json!(RollingCursor {
                rolling: CatalogueCursor { after, ..cursor }
            }))
        } else {
            self.checkpoint.rolling = Some(RollingState {
                after,
                completed_at: until,
            });
            None
        };
        Ok(Page {
            changes,
            next,
            ..Page::default()
        })
    }

    pub(super) fn catalogue_page(&mut self, cursor: &Value) -> Result<Page> {
        let cursor = if cursor.is_null() {
            let through = self.latest_id()?;
            if through == 0 {
                return Ok(Page::default());
            }
            CatalogueCursor { after: 0, through }
        } else {
            serde_json::from_value(cursor.clone()).context("Invalid AniList catalogue cursor")?
        };
        self.catalogue(&cursor)
    }

    pub(super) fn refresh(payload: &Value) -> RefreshPolicy {
        let days = match payload["status"].as_str() {
            Some("RELEASING") => 7,
            Some("NOT_YET_RELEASED") => 14,
            Some("HIATUS") => 30,
            _ => return RefreshPolicy::OnChange,
        };
        RefreshPolicy::Rolling {
            interval_seconds: NonZeroU32::new(days * 86_400).unwrap(),
        }
    }

    pub(super) fn fetch_media(
        &mut self,
        requests: &[FetchRequest],
    ) -> Result<Vec<Option<ObservedRecord>>> {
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
        let mut records = self.observe_media(fetched);
        Ok(ids.into_iter().map(|id| records.remove(&id)).collect())
    }
}
