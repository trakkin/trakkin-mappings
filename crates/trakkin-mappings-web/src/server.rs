use std::{env, future::IntoFuture, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use axum::{
    Router,
    http::{HeaderValue, header},
    routing::get,
};
use sqlx::postgres::PgPoolOptions;
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};
use tower_http::set_header::SetResponseHeaderLayer;
use trakkin_mappings_index::Index;
use trakkin_web::PublicUrl;

use crate::{
    explore, health,
    state::{App, WebState},
};

const PUBLIC_URL: &str = "TRAKKIN_MAPPINGS_WEB_PUBLIC_URL";

pub struct Server {
    listener: tokio::net::TcpListener,
    app: WebState,
}

pub(crate) fn router(app: WebState) -> Router {
    let definitions = trakkin_mappings_source::registry::Definitions::current();
    let router = Router::new()
        .route("/api/explore", get(explore::explore))
        .route("/api/entity", get(explore::entity))
        .route("/api/mapping/{id}", get(explore::mapping))
        .route("/api/sources", get(explore::sources));
    app.public_url
        .mount(router)
        .route("/livez", get(health::livez))
        .route("/readyz", get(health::readyz))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("base-uri 'none'; frame-ancestors 'none'; form-action 'self'"),
        ))
        .layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| {
                definitions.scope(next.run(request))
            },
        ))
        .with_state(app)
}

fn public_url() -> Result<PublicUrl> {
    match env::var(PUBLIC_URL) {
        Ok(value) => PublicUrl::parse(&value).with_context(|| {
            format!("Invalid {PUBLIC_URL}: expected an HTTP(S) origin and optional path prefix")
        }),
        Err(env::VarError::NotPresent) => Ok(PublicUrl::default()),
        Err(error) => Err(error).context(PUBLIC_URL),
    }
}

impl Server {
    pub async fn bind(database_url: String) -> Result<Self> {
        let bind = health::bind_address()?;
        let public_url = public_url()?;
        let pool = PgPoolOptions::new()
            .max_connections(16)
            .connect(&database_url)
            .await?;
        Index::install(&pool).await?;
        trakkin_mappings_source::storage::install(&pool).await?;
        let app = Arc::new(App::new(pool, public_url));
        let listener = tokio::net::TcpListener::bind(bind).await?;
        Ok(Self { listener, app })
    }

    pub async fn serve(self) -> Result<()> {
        let Self { listener, app } = self;
        let pool = app.pool.clone();
        eprintln!(
            "Trakkin Mappings listening on http://{}",
            listener.local_addr()?
        );
        let (stop, shutdown) = tokio::sync::oneshot::channel();
        let mut server = std::pin::pin!(
            axum::serve(listener, router(app))
                .with_graceful_shutdown(async {
                    let _ = shutdown.await;
                })
                .into_future()
        );
        tokio::select! {
            result = &mut server => result?,
            signal = shutdown_signal() => {
                signal?;
                let _ = stop.send(());
                tokio::time::timeout(Duration::from_secs(5), server).await.context("HTTP drain timed out")??;
            }
        }
        tokio::time::timeout(Duration::from_secs(2), pool.close())
            .await
            .context("database shutdown timed out")?;
        Ok(())
    }
}

async fn shutdown_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}
