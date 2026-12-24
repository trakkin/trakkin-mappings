mod changelog;
#[cfg(test)]
mod check;
mod maintenance;
mod showcase;

use std::{net::Ipv4Addr, path::Path};

use anyhow::{Result, ensure};
use clap::Parser;
use sqlx::PgPool;
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
};
use trakkin_fixtures::{
    Options, Scenario,
    Service::{AnimeTracker, TvTracker},
    Universe, corpus,
    sandbox::{self, Sandbox},
};
use trakkin_mappings_changelog::Changelog;
use trakkin_mappings_cli::worker;
use trakkin_mappings_discovery as discovery;
use trakkin_mappings_index::Index;
use trakkin_mappings_source::{
    registry::Definitions,
    storage,
    testing::{Database, generated},
};
use trakkin_mappings_web::testing;

use maintenance::Catalog;

#[derive(Parser, Default)]
struct Args {
    #[command(flatten)]
    options: Options,
    #[arg(long, default_value_t = 18727)]
    port: u16,
    #[arg(
        long,
        conflicts_with_all = ["remove", "advance", "reset"],
        help = "Run with disposable demo state"
    )]
    temporary: bool,
    #[arg(long, conflicts_with_all = ["advance", "reset"], help = "Remove the stopped demo and its data")]
    remove: bool,
    #[arg(
        long,
        help = "Toggle the availability of one upstream identifier before discovery"
    )]
    advance: bool,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let temporary = args.temporary.then(tempfile::tempdir).transpose()?;
    let parent = temporary.as_ref().map_or_else(
        || Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")),
        |dir| dir.path(),
    );
    if args.remove {
        return Sandbox::remove(parent);
    }
    run(parent, args, async |_| {
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result?,
            _ = terminate.recv() => (),
        }
        Ok(())
    })
}

fn run(
    parent: &Path,
    args: Args,
    stop: impl AsyncFnOnce(std::net::SocketAddr) -> Result<()>,
) -> Result<()> {
    let sandbox = Sandbox::open(parent, &args.options)?;
    let world = &sandbox.world;
    ensure!(
        !args.advance || !world.has(Scenario::Empty),
        "The empty demo has no identifiers to update."
    );
    let root = sandbox.root.join("corpus");
    let new = !root.try_exists()?;
    corpus::generate(&root, world, true)?;
    if new && !world.has(Scenario::Empty) {
        changelog::commits(&root, world)?;
    }
    let mut checkout = corpus::checkout(&root)?;
    let db = Database::open(&sandbox.root)?;
    let url = db.url.as_str();
    let definitions = Definitions::new(Some("demo"), &generated::SOURCES)?;
    let update = sandbox.root.join("update.json");
    let updated = (update.try_exists()? && sandbox::read::<bool>(&update)?) ^ args.advance;
    let catalog = Catalog {
        root,
        url: url.into(),
        world: world.clone(),
        updated,
    };
    if !world.has(Scenario::Empty) {
        sandbox::save(&update, &updated)?;
        definitions.run(|| catalog.sync(None, &worker::Progress::default()))?;
    }
    tokio::runtime::Runtime::new()?.block_on(definitions.scope(async {
        let pool = PgPool::connect(url).await?;
        Index::install(&pool).await?;
        storage::install(&pool).await?;
        discovery::install(&pool).await?;
        Changelog::install(&pool).await?;
        let queue = worker::connect(url).await?;
        let progress = worker::Progress::default();
        if !world.has(Scenario::Empty) {
            if new {
                changelog::entries(&pool).await?;
            }
            catalog.record(&pool, None).await?;
        }
        catalog.refresh(&pool, &mut checkout, &progress).await?;
        catalog.propose(&pool, &mut checkout, &progress).await?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, args.port)).await?;
        let address = listener.local_addr()?;
        let drafts = drafts(world);
        let router = testing::router(pool.clone(), url.into(), checkout, address, &drafts).await?;
        let workers = worker::run(&queue, move |job, source, progress| {
            catalog.execute(job, source, progress)
        });
        eprintln!("State: {}", sandbox.root.display());
        tokio::select! {
            result = axum::serve(listener, router) => result?,
            result = stop(address) => result?,
            () = workers => unreachable!(),
        }
        pool.close().await;
        Ok(())
    }))
}

fn drafts(world: &Universe) -> Vec<String> {
    let count = if world.has(Scenario::Editorial) {
        12
    } else {
        2
    };
    (8..=world.pairs())
        .step_by(4)
        .take(count)
        .map(|id| {
            format!(
                "{} <=> {}\n",
                TvTracker.reference(id),
                AnimeTracker.reference(id)
            )
        })
        .collect()
}
