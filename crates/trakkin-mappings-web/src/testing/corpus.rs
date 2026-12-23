use std::{fs, path::Path};

use trakkin_mappings_corpus::{Commit, Corpus, GitRepository, testing::git};

pub(crate) fn checkout(path: &Path) -> (Corpus, Commit) {
    git(path, &["init", "--object-format=sha1", "-b", "main"]);
    fs::write(
        path.join("manifest.toml"),
        concat!(
            "version = 1\ninstance = 'test'\nlicenses = ['CC0-1.0']\n",
            "agreement = { title = 'Agreement', url = 'https://example.invalid/CLA.md' }\n",
            "[namespaces]\n'example.left' = {}\nlibrary = {}\n",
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
