use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    time::Duration,
};

use aws_lc_rs::{
    encoding::{AsDer, Pkcs8V1Der},
    rsa::{KeyPair, KeySize},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tempfile::TempDir;
use trakkin_mappings_source::testing::filter_query;

use super::rules;
use crate::RUNNER;

pub(super) struct ReviewServer {
    process: Child,
    _cache: TempDir,
    client: reqwest::Client,
    url: String,
}

impl ReviewServer {
    pub(super) async fn start(database: &str, pool: &sqlx::PgPool, auto_publish: bool) -> Self {
        let cache = tempfile::tempdir().unwrap();
        let process = RUNNER
            .command()
            .args(["serve"])
            .env_clear()
            .env("TRAKKIN_MAPPINGS_CORPUS_CACHE", cache.path())
            .env("TRAKKIN_MAPPINGS_DATABASE_URL", database)
            .env("TRAKKIN_MAPPINGS_AUTO_PUBLISH", auto_publish.to_string())
            .env("TRAKKIN_MAPPINGS_RULES", rules().join("discovery"))
            .env("TRAKKIN_MAPPINGS_WEB_BIND", "127.0.0.1:0")
            .env("TRAKKIN_MAPPINGS_WEB_GITHUB_REPOSITORY", "fixture/review")
            .env("TRAKKIN_MAPPINGS_WEB_GITHUB_CLIENT_ID", "fixture")
            .env("TRAKKIN_MAPPINGS_WEB_GITHUB_CLIENT_SECRET", "fixture")
            .env("TRAKKIN_MAPPINGS_WEB_GITHUB_APP_ID", "42")
            .env("TRAKKIN_MAPPINGS_WEB_GITHUB_INSTALLATION_ID", "123")
            .env(
                "TRAKKIN_MAPPINGS_WEB_GITHUB_PRIVATE_KEY_FILE",
                app_key(cache.path()),
            )
            .env("TRAKKIN_MAPPINGS_WEB_GITHUB_WEBHOOK_SECRET", "fixture")
            .env(
                "TRAKKIN_MAPPINGS_WEB_PUBLIC_URL",
                "https://mappings.trakkin.dev/video",
            )
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut web = Self {
            process,
            _cache: cache,
            client: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(5))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            url: String::new(),
        };
        let stderr = web.process.stderr.take().unwrap();
        let ready = tokio::task::spawn_blocking(move || {
            let mut lines = BufReader::new(stderr).lines().map_while(Result::ok);
            for line in lines.by_ref() {
                if let Some(address) =
                    line.strip_prefix("Trakkin Mappings listening on http://127.0.0.1:")
                {
                    std::thread::spawn(move || lines.for_each(|line| eprintln!("{line}")));
                    return format!("http://127.0.0.1:{}/video", address.parse::<u16>().unwrap());
                }
                eprintln!("{line}");
            }
            panic!("review server exited before binding")
        });
        web.url = tokio::time::timeout(Duration::from_secs(10), ready)
            .await
            .unwrap()
            .unwrap();
        sqlx::raw_sql(r#"
INSERT INTO mappings_web.account VALUES (7, 'reviewer', 'contributor', now(), now()+interval '1 day', now());
INSERT INTO mappings_web.session(hash,account,csrf,token,expires_at)
VALUES ('sha256:'||encode(sha256(convert_to(repeat('b',64),'UTF8')),'hex'),7,'fixture','',now()+interval '1 day');
"#).execute(pool).await.unwrap();
        web
    }

    pub(super) async fn page(&self, path: &str, params: &[(&str, &str)]) -> Value {
        self.client
            .get(format!("{}/api{path}", self.url))
            .query(params)
            .header("cookie", format!("trakkin_session={}", "b".repeat(64)))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    pub(super) async fn accept(&self, proposals: Value) -> reqwest::Response {
        self.post(
            "/contribute",
            json!({
                "csrf": "fixture", "action": "accept", "version": 0, "proposals": proposals
            }),
        )
        .await
    }

    pub(super) async fn manage_job(&self, body: Value) -> reqwest::Response {
        self.post("/admin/jobs", body).await
    }

    pub(super) async fn cancel_job(&self, id: &Value) {
        let response = self
            .manage_job(json!({"action": "cancel", "id": id, "csrf": "fixture"}))
            .await;
        assert_eq!(response.status(), 202);
        self.wait_for_job(id, "cancelled").await;
    }

    async fn post(&self, path: &str, body: Value) -> reqwest::Response {
        self.client
            .post(format!("{}/api{path}", self.url))
            .header("cookie", format!("trakkin_session={}", "b".repeat(64)))
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    pub(super) async fn wait_for_job(&self, id: &Value, status: &str) {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let jobs = self.page("/admin/jobs", &[]).await;
                let overview = &jobs["overview"];
                if ["active", "recent"]
                    .into_iter()
                    .flat_map(|group| overview[group].as_array().unwrap())
                    .any(|run| run["id"] == *id && run["status"] == status)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap();
    }

    pub(super) async fn check_login(&self) {
        let login = self
            .client
            .get(format!("{}/login", self.url))
            .send()
            .await
            .unwrap();
        let authorize = reqwest::Url::parse(login.headers()["location"].to_str().unwrap()).unwrap();
        assert_eq!(authorize.host_str(), Some("github.com"));
        assert!(
            authorize
                .query_pairs()
                .any(|(key, value)| key == "redirect_uri"
                    && value == "https://mappings.trakkin.dev/video/auth/github/callback")
        );
        let cookie = login.headers()["set-cookie"].to_str().unwrap();
        assert!(cookie.starts_with("trakkin_oauth="));
        assert!(cookie.ends_with("; Path=/video; HttpOnly; SameSite=Lax; Max-Age=600; Secure"));
        assert!(!cookie.contains("Domain="));
    }

    pub(super) async fn check_filters(&self) {
        let filter = filter_query(
            "all",
            &[("co.anilist.episode_duration_minutes", "eq", &["9999"])],
        );
        for (path, context, field) in [
            ("/explore", ("context", "mappings"), "Mapping operator"),
            ("/explore", ("context", "catalog"), "Native ID"),
            ("/contribute", ("queue", "suggestions"), "Discovery rule"),
            ("/contribute", ("queue", "unmapped"), "Native ID"),
        ] {
            let page = self.page(path, &[context, ("filter", &filter)]).await;
            let fields = page["search_hints"]["fields"].as_array().unwrap();
            assert!(
                fields.iter().any(|item| item["label"] == field),
                "{}",
                context.1
            );
            for name in [
                "co.anilist.episode_duration_minutes",
                "net.myanimelist.title",
            ] {
                assert!(fields.iter().any(|item| item["name"] == name));
            }
            assert_eq!(page["rows"], json!([]), "{}", context.1);
            assert!(page["error"].is_null());
            if path == "/contribute" {
                assert_eq!(page["statuses"], json!([]));
            }
        }
    }

    pub(super) async fn open(&self, revision: &str, version: &str) {
        let session = self.page("/session", &[]).await;
        assert_eq!(session["runner"], "Video");
        let page = self
            .page("/contribute", &[("revision", revision), ("item", version)])
            .await;
        assert_eq!(page["kind"], "suggestions");
        assert_eq!(page["selected"], version);
        assert_eq!(page["acceptable"], true);
        assert!(page["view"].is_object());
    }
}

impl Drop for ReviewServer {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn app_key(directory: &Path) -> PathBuf {
    let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let der: Pkcs8V1Der<'_> = key.as_der().unwrap();
    let pem = directory.join("app.pem");
    fs::write(
        &pem,
        format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            STANDARD.encode(der.as_ref())
        ),
    )
    .unwrap();
    pem
}
