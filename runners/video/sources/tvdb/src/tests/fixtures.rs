use serde_json::{Value, json};

pub(super) fn series_fixture(series: u64, order: &str, seasons: Value) -> Value {
    let kind = if order == "dvd" { 2 } else { 1 };
    json!({"id":series,"name":format!("Series {series}"),"defaultSeasonType":kind,
        "seasonTypes":[{"id":kind,"type":order}],"seasons":seasons})
}

pub(super) fn ordered_fixture(series: u64, episodes: Value) -> Value {
    json!({"status":"success","data":{"series":{"id":series},"episodes":episodes},"links":{"next":null}})
}
