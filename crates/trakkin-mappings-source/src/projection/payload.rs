use serde_json::Value;

pub fn text_fields<'a>(value: &'a Value, fields: &[&str]) -> impl Iterator<Item = &'a str> {
    fields.iter().filter_map(|field| value[*field].as_str())
}

pub fn aliases<'a>(value: &'a Value, fields: &[&str]) -> impl Iterator<Item = &'a str> {
    fields
        .iter()
        .flat_map(|field| value[*field].as_array().into_iter().flatten())
        .filter_map(|row| {
            row.as_str()
                .or_else(|| row["title"].as_str())
                .or_else(|| row["name"].as_str())
        })
}

pub fn year(date: &Value) -> Option<u64> {
    date.as_str()?.get(..4)?.parse().ok()
}

pub fn release_date(value: &str) -> Option<&str> {
    let date = value.get(..10)?;
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    Some(date)
}

pub fn numeric_external(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| {
            let raw = value.as_str()?;
            raw.bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| raw.parse().ok())
                .flatten()
        })
        .filter(|id| *id > 0)
}

pub fn public_https_url(raw: &str) -> Option<String> {
    if raw.len() > 2048 || raw.chars().any(char::is_control) {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    (url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.into())
}
