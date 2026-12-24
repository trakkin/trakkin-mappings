use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result};
use postgresql_embedded::{Settings, blocking::PostgreSQL};
use tempfile::TempDir;
use url::Url;

const VERSION: &str = "19.0.0";

pub struct Database {
    postgresql: PostgreSQL,
    pub url: Url,
    _directory: Option<TempDir>,
}

impl Database {
    /// Starts a temporary database.
    ///
    /// Initializing PostgreSQL takes longer than most tests, so they copy one shared directory.
    pub fn start() -> Self {
        let directory = tempfile::tempdir().unwrap();
        copy_directory(&shared_directory().unwrap(), directory.path()).unwrap();
        let mut database = Self::open(directory.path()).unwrap();
        database._directory = Some(directory);
        database
    }

    pub fn open(root: &Path) -> Result<Self> {
        let mut settings = settings()?;
        settings.version = format!("={VERSION}").parse()?;
        settings.data_dir = root.join("data");
        settings.temporary = false;
        settings.password_file = root.join(".pgpass");
        settings.host = "127.0.0.1".into();
        settings.configuration = [
            ("listen_addresses", "127.0.0.1"),
            ("unix_socket_directories", ""),
        ]
        .map(|(name, value)| (name.into(), value.into()))
        .into();
        settings.timeout = Some(Duration::from_secs(30));
        let password = root.join("password");
        if password.try_exists()? {
            settings.password = fs::read_to_string(password)?;
        } else {
            fs::write(password, &settings.password)?;
        }
        let lock = if let Some(path) = std::env::var_os("TRAKKIN_MAPPINGS_TEST_POSTGRES_DIR") {
            settings.installation_dir = path.into();
            settings.trust_installation_dir = true;
            None
        } else {
            Some(lock(&settings.installation_dir, "install")?)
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

/// Returns the library's defaults without the two temporary directories it creates for them.
fn settings() -> Result<Settings> {
    let settings = Settings::new();
    fs::remove_dir(&settings.data_dir)?;
    fs::remove_dir(settings.password_file.parent().context("missing parent")?)?;
    Ok(settings)
}

fn shared_directory() -> Result<PathBuf> {
    let root = settings()?.installation_dir;
    let directory = root.join(format!(".trakkin-test-data-{VERSION}"));
    let _lock = lock(&root, "data")?;
    if !directory.try_exists()? {
        let staging = tempfile::tempdir_in(&root)?;
        drop(Database::open(staging.path())?);
        fs::rename(staging.keep(), &directory)?;
    }
    Ok(directory)
}

fn lock(root: &Path, name: &str) -> Result<File> {
    fs::create_dir_all(root)?;
    let lock = File::create(root.join(format!(".trakkin-test-{name}.lock")))?;
    lock.lock()?;
    Ok(lock)
}

fn copy_directory(source: &Path, destination: &Path) -> io::Result<()> {
    fs::create_dir_all(destination)?;
    fs::set_permissions(destination, fs::metadata(source)?.permissions())?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let destination = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_directory(&entry.path(), &destination)?;
        } else {
            fs::copy(entry.path(), destination)?;
        }
    }
    Ok(())
}
