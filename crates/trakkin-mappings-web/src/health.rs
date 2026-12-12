use std::{env, io, time::Duration};

use axum::{extract::State, http::StatusCode};

use crate::state::WebState;

pub(crate) const BIND_VARIABLE: &str = "TRAKKIN_MAPPINGS_WEB_BIND";
pub(crate) const DEFAULT_BIND: &str = "127.0.0.1:8888";

pub(crate) async fn livez() -> StatusCode {
    StatusCode::OK
}

pub(crate) async fn readyz(State(app): State<WebState>) -> StatusCode {
    match tokio::time::timeout(
        Duration::from_secs(2),
        sqlx::query("SELECT 1").execute(&app.pool),
    )
    .await
    {
        Ok(Ok(_)) => StatusCode::OK,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}

pub(crate) fn bind_address() -> io::Result<String> {
    match env::var(BIND_VARIABLE) {
        Ok(address) if !address.trim().is_empty() => Ok(address),
        Err(env::VarError::NotPresent) => Ok(DEFAULT_BIND.to_owned()),
        _ => Err(io::Error::other("invalid web bind address")),
    }
}

pub fn healthcheck() -> io::Result<()> {
    trakkin_web::healthcheck(bind_address()?)
}
