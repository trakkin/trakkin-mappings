use std::{fs, path::Path, time::Duration};

use anyhow::Result;
use fs2::FileExt;
use postgresql_embedded::{SettingsBuilder, blocking::PostgreSQL};
use tempfile::TempDir;
use url::Url;

pub struct Database {
    postgresql: PostgreSQL,
    pub url: Url,
    _directory: Option<TempDir>,
}

impl Database {
    pub fn start() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let mut database = Self::open(directory.path()).unwrap();
        database._directory = Some(directory);
        database
    }

    pub fn open(root: &Path) -> Result<Self> {
        let mut builder = SettingsBuilder::new()
            .version("=19.0.0".parse()?)
            .data_dir(root.join("data"))
            .temporary(false)
            .password_file(root.join(".pgpass"))
            .host("127.0.0.1")
            .port(0)
            .username("postgres")
            .config("listen_addresses", "127.0.0.1")
            .config("unix_socket_directories", "")
            .timeout(Some(Duration::from_secs(30)));
        let installation = std::env::var_os("TRAKKIN_MAPPINGS_TEST_POSTGRES_DIR");
        if let Some(path) = &installation {
            builder = builder.installation_dir(path).trust_installation_dir(true);
        }
        let mut settings = builder.build();
        let password = root.join("password");
        if password.try_exists()? {
            settings.password = fs::read_to_string(password)?;
        } else {
            fs::write(password, &settings.password)?;
        }
        let lock = if installation.is_none() {
            fs::create_dir_all(&settings.installation_dir)?;
            let lock = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(settings.installation_dir.join(".trakkin-test-install.lock"))?;
            FileExt::lock_exclusive(&lock)?;
            Some(lock)
        } else {
            None
        };
        let mut postgresql = PostgreSQL::new(settings);
        postgresql.setup()?;
        drop(lock);
        postgresql.start()?;
        let url = Url::parse(&postgresql.settings().url("test"))?;
        let database = Self {
            postgresql,
            url,
            _directory: None,
        };
        if !database.postgresql.database_exists("test")? {
            database.postgresql.create_database("test")?;
        }
        Ok(database)
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let _ = self.postgresql.stop();
    }
}
