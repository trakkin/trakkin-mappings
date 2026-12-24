use std::{env, future::IntoFuture, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::{HeaderValue, header},
    routing::{get, post},
};
use sqlx::postgres::PgPoolOptions;
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};
use tower_http::set_header::SetResponseHeaderLayer;
use trakkin_mappings_changelog::Changelog;
use trakkin_mappings_index::Index;
use trakkin_web::{LIVE_PATH, PublicUrl, READY_PATH};

use crate::{
    admin, auth, author, catalog, changelog, entry,
    github::GitHub,
    health, mappings, partly_mapped,
    publication::{self, draft, submissions},
    state::{App, WebState},
    suggestions,
};

const PUBLIC_URL: &str = "TRAKKIN_MAPPINGS_WEB_PUBLIC_URL";

pub struct Server {
    listener: tokio::net::TcpListener,
    app: WebState,
}

pub(crate) fn router(app: WebState) -> Router {
    let definitions = trakkin_mappings_source::registry::Definitions::current();
    let router = Router::new()
        .route("/login", get(auth::login))
        .route(auth::CALLBACK_PATH, get(auth::callback))
        .route("/logout", post(auth::logout))
        .route("/api/session", get(auth::session))
        .route("/api/entries", get(catalog::entries))
        .route("/api/entry", get(entry::entry))
        .route("/api/mappings", get(mappings::mappings))
        .route("/api/sources", get(catalog::sources))
        .route("/api/changelog", get(changelog::changelog))
        .route("/api/changelog/{day}", get(changelog::mappings))
        .route("/api/admin", get(admin::admin))
        .route(
            "/api/admin/jobs",
            get(admin::jobs::jobs).post(admin::jobs::manage),
        )
        .route("/api/suggestion", get(suggestions::suggestion))
        .route(
            "/api/suggestions",
            get(suggestions::suggestions).post(suggestions::decide),
        )
        .route(
            "/api/partly-mapped",
            get(partly_mapped::partly_mapped).post(partly_mapped::dismiss),
        )
        .route("/api/compose", get(author::compose).post(author::edit))
        .route("/api/compose/positions", get(author::positions))
        .route("/api/picker", get(author::picker))
        .route("/api/draft", get(draft::draft))
        .route("/api/draft/change", get(draft::change))
        .route("/api/draft/discard", post(draft::discard))
        .route("/api/draft/preview", get(draft::preview))
        .route("/api/draft/submit", post(draft::submit))
        .route("/api/submissions", get(submissions::http::submissions))
        .route(
            "/api/submission",
            get(submissions::http::submission).post(submissions::http::update),
        );
    #[cfg(feature = "bundled")]
    let router = crate::frontend::mount(router, &app.public_url);
    let router = router.layer(DefaultBodyLimit::max(128 * 1024)).route(
        "/webhooks/github",
        post(publication::webhook).layer(DefaultBodyLimit::max(2 * 1024 * 1024)),
    );
    app.public_url
        .mount(router)
        .route(LIVE_PATH, get(health::livez))
        .route(READY_PATH, get(health::readyz))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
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
            HeaderValue::from_static(
                "base-uri 'none'; frame-ancestors 'none'; form-action 'self' https://github.com",
            ),
        ))
        .layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| {
                definitions.scope(next.run(request))
            },
        ))
        .with_state(app)
}

pub(crate) fn public_url(default: Option<&str>) -> Result<PublicUrl> {
    let configured = match env::var(PUBLIC_URL) {
        Ok(value) => Some(value),
        Err(env::VarError::NotPresent) => None,
        Err(error) => return Err(error).context(PUBLIC_URL),
    };
    match configured.as_deref().or(default) {
        Some(value) => PublicUrl::parse(value).with_context(|| {
            format!("Invalid {PUBLIC_URL}: expected an HTTP(S) origin and optional path prefix")
        }),
        None => Ok(PublicUrl::default()),
    }
}

impl Server {
    pub async fn bind(database_url: String, maintenance: crate::Maintenance) -> Result<Self> {
        let bind = health::bind_address()?;
        let public_url = public_url(None)?;
        let github = GitHub::from_env(&public_url)?;
        if maintenance.auto_publish {
            github
                .as_ref()
                .context("Configure the GitHub App before enabling automatic publication")?;
        }
        let pool = PgPoolOptions::new()
            .max_connections(16)
            .connect(&database_url)
            .await?;
        Index::install(&pool).await?;
        trakkin_mappings_source::storage::install(&pool).await?;
        Changelog::install(&pool).await?;
        sqlx::migrate!().run(&pool).await?;
        let mut app = App::new(pool, database_url, public_url, github);
        app.maintenance = Some(maintenance);
        let app = Arc::new(app);
        match &app.github {
            Some(github) => eprintln!(
                "Contributions target {}; admins are {}",
                github.api.repository, github.admins
            ),
            None => eprintln!("GitHub is not configured; sign-in and contribution are disabled"),
        }
        let listener = tokio::net::TcpListener::bind(bind).await?;
        Ok(Self { listener, app })
    }

    pub fn discovery_publisher(&self) -> Option<crate::DiscoveryPublisher> {
        self.app
            .auto_publish()
            .then(|| crate::DiscoveryPublisher(self.app.clone()))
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
