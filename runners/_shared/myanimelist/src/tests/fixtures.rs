use std::time::Duration;

use serde_json::{Value, json};
use trakkin_mappings_source::{
    Mode, Page,
    inventory::{InventoryDiscovery, InventoryDiscoveryRequest},
    storage::PostgresStore,
    testing::{self, Database, Reply, reply},
};

use crate::{Media, MyAnimeList};

pub(super) const ANIME_IDS: &str = "/anime/ids?unapproved=true&include=approved";

pub(super) fn provider(endpoint: &str, media: Media) -> MyAnimeList {
    MyAnimeList::with_endpoint_and_interval("fixture-server-key", endpoint, media, Duration::ZERO)
        .unwrap()
}

pub(super) fn inventory_store(domains: &[&str]) -> (Database, PostgresStore) {
    let database = Database::start();
    let mut storage =
        PostgresStore::connect(database.url.as_str(), "net.myanimelist", domains).unwrap();
    storage.begin().unwrap();
    (database, storage)
}

pub(super) fn discover_inventory(
    provider: &mut MyAnimeList,
    storage: &mut PostgresStore,
    run: &str,
    mode: Mode,
    watermark: Option<i64>,
    cursor: &Value,
    until: i64,
) -> anyhow::Result<Page> {
    provider.discover_inventory(
        InventoryDiscoveryRequest {
            mode,
            watermark,
            cursor,
            until,
        },
        &mut storage.run_inventory(run)?,
    )
}

pub(super) fn remember(storage: &mut PostgresStore, key: &str, value: &Value, mut metadata: Value) {
    use trakkin_mappings_source::storage::{Batch, Commit, Update};
    let deadline = metadata
        .as_object_mut()
        .and_then(|fields| fields.remove("refresh_after"))
        .and_then(|value| value.as_i64());
    storage
        .commit_with_refresh(
            Commit {
                state: &json!({}),
                seen: &[],
                run_id: "fixture",
                batch: &Batch {
                    updates: [(key.to_owned(), Update::record(value, metadata).unwrap())].into(),
                },
            },
            &[(key.to_owned(), deadline)].into(),
        )
        .unwrap();
}

pub(super) fn catalogue(approved: &[u64], unapproved: &[u64]) -> Value {
    let rows: Vec<_> = [(approved, true), (unapproved, false)]
        .into_iter()
        .flat_map(|(ids, approved)| {
            ids.iter()
                .map(move |id| json!({"mal_id":id,"approved":approved}))
        })
        .collect();
    json!({"total":rows.len(),"data":rows})
}

pub(super) fn inventory(identifiers: &[u64]) -> Value {
    json!({"total":identifiers.len(),"data":identifiers})
}

pub(super) fn record(identifier: u64) -> Value {
    json!({"data":{"mal_id":identifier,"title":format!("Title {identifier}"),"approved":true,"type":"TV","episodes":12,"relations":[]}})
}

pub(super) fn batch(domain: &str, identifiers: &[u64]) -> Value {
    let rows: Vec<_> = identifiers
        .iter()
        .map(|&identifier| {
            let mut row = json!({"mal_id":identifier, "full":record(identifier)["data"]});
            if domain == "anime" {
                row["episodes"] = json!([]);
            } else {
                row["full"] = json!({"mal_id":identifier,"title":format!("Title {identifier}"),"approved":true,"type":"Manga","chapters":12,"volumes":2,"relations":[]});
            }
            row
        })
        .collect();
    json!({"data":rows, "missing_ids":[]})
}

pub(super) fn detail_request(request: &str) -> (String, Vec<u64>) {
    assert!(request.contains("x-server-key: fixture-server-key\r\n"));
    let target = request
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap();
    let url = reqwest::Url::parse(&format!("http://fixture{target}")).unwrap();
    let segments: Vec<_> = url.path_segments().unwrap().collect();
    assert_eq!(segments.len(), 2);
    assert_eq!(segments[1], "bulk");
    let domain = segments[0];
    let query: std::collections::BTreeMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(query.len(), 2);
    assert_eq!(
        query["include"],
        if domain == "anime" {
            "full,episodes"
        } else {
            "full"
        }
    );
    let identifiers: Vec<_> = query["ids"]
        .split(',')
        .map(|id| id.parse().unwrap())
        .collect();
    assert!((1..=25).contains(&identifiers.len()));
    (domain.into(), identifiers)
}

pub(super) fn missing_in_batch(domain: &str, present: &[u64], missing: &[u64]) -> Value {
    let mut response = batch(domain, present);
    response["missing_ids"] = json!(missing);
    response
}

pub(super) fn episode_page(last_page: u64, has_next: bool, episodes: Value) -> Value {
    json!({"pagination":{"last_visible_page":last_page,"has_next_page":has_next},"data":episodes})
}

pub(super) fn missing_detail(expected: &'static str) -> Reply {
    Reply {
        status: 404,
        expected,
        body: br#"{"type":"ResourceNotFoundException"}"#.to_vec(),
    }
}

pub(super) fn requests(keys: &[&str]) -> Vec<trakkin_mappings_source::FetchRequest> {
    keys.iter()
        .map(|key| trakkin_mappings_source::FetchRequest {
            key: (*key).into(),
            descriptor: json!({}),
        })
        .collect()
}

pub(super) fn archive(data: Value, page: u64, total: u64, more: bool) -> Value {
    json!({"data":data,"pagination":{"current_page":page,"has_next_page":more,"items":{"total":total}}})
}

pub(super) fn catalogue_replies(replies: Vec<Reply>) -> Vec<Reply> {
    let mut expanded = Vec::new();
    for response in replies {
        let paths = match response.expected {
            ANIME_IDS => [
                "/anime/denied?page=1&limit=100",
                "/anime/deleted?page=1&limit=100",
            ]
            .as_slice(),
            _ => &[],
        };
        expanded.push(response);
        for &path in paths {
            expanded.push(reply(path, archive(json!([]), 1, 0, false)));
        }
    }
    expanded
}

pub(super) fn server(replies: Vec<Reply>) -> (String, std::thread::JoinHandle<()>) {
    testing::server(catalogue_replies(replies))
}
