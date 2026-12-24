use std::{fs, path::Path};

use trakkin_mappings_corpus::{
    Commit, Corpus, GitRepository,
    testing::{Repository, git},
};
use trakkin_mappings_index::Index;
use trakkin_mappings_language::parse;
use trakkin_mappings_source::testing::{Database, fixture};
use trakkin_web::PublicUrl;

use crate::state::{App, WebState};

pub(crate) fn serve(
    publish: impl FnOnce(&str),
    mappings: Option<&[&str]>,
    check: impl AsyncFnOnce(WebState),
) {
    fixture::install();
    let database = Database::start();
    let url = database.url.as_str();
    publish(url);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let pool = sqlx::PgPool::connect(url).await.unwrap();
            Index::install(&pool).await.unwrap();
            let app = App::new(pool, url.into(), PublicUrl::default(), None);
            if let Some(mappings) = mappings {
                let repository = Repository::init();
                let (mut corpus, _) = checkout(repository.root());
                let mut records = mappings.to_vec();
                records.sort_by_key(|text| parse(text).unwrap().records()[0].assertion_id());
                let shard = "mappings/example.left+example.right/00/1.trk";
                repository.write(shard, records.join("\n"));
                repository.commit();
                let plan = corpus.compact_revision(None, None).unwrap();
                let index = &app.index;
                index.bind("test", &corpus.location(), false).await.unwrap();
                index.rebuild_compact(&corpus, &plan, None).await.unwrap();
            }
            check(WebState::new(app)).await;
        });
}

pub(crate) fn checkout(path: &Path) -> (Corpus, Commit) {
    git(path, &["init", "--object-format=sha1", "-b", "main"]);
    fs::write(
        path.join("manifest.toml"),
        concat!(
            "version = 1\ninstance = 'test'\nlicenses = ['CC0-1.0']\n",
            "agreement = { title = 'Agreement', url = 'https://example.invalid/CLA.md' }\n",
            "[namespaces]\n'example.left' = {}\n'example.right' = {}\nlibrary = {}\n",
        ),
    )
    .unwrap();
    git(path, &["add", "manifest.toml"]);
    git(path, &["commit", "-m", "Corpus fixture"]);
    let repository = GitRepository::open(path).unwrap();
    let revision = repository.head("refs/heads/main").unwrap();
    (
        Corpus::local(repository, "refs/heads/main", "test").unwrap(),
        revision,
    )
}
