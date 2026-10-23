use std::{
    io::{BufRead, BufReader},
    process::{Child, Stdio},
    time::Duration,
};

use serde_json::{Value, json};

use crate::RUNNER;

pub(super) struct Server {
    process: Child,
    client: reqwest::Client,
    url: String,
}

impl Server {
    pub(super) async fn start(database: &str) -> Self {
        let process = RUNNER
            .command()
            .args(["serve"])
            .env_clear()
            .env("TRAKKIN_MAPPINGS_DATABASE_URL", database)
            .env("TRAKKIN_MAPPINGS_WEB_BIND", "127.0.0.1:0")
            .env("TRAKKIN_MAPPINGS_WEB_GITHUB_REPOSITORY", "fixture/mappings")
            .env("TRAKKIN_MAPPINGS_WEB_GITHUB_CLIENT_ID", "fixture")
            .env("TRAKKIN_MAPPINGS_WEB_GITHUB_CLIENT_SECRET", "fixture")
            .env(
                "TRAKKIN_MAPPINGS_WEB_PUBLIC_URL",
                "https://mappings.trakkin.dev/video",
            )
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut web = Self {
            process,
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
            panic!("server exited before binding")
        });
        web.url = tokio::time::timeout(Duration::from_secs(10), ready)
            .await
            .unwrap()
            .unwrap();
        web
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

    pub(super) async fn check_search(&self) {
        for context in ["mappings", "catalog"] {
            let page: Value = self
                .client
                .get(format!("{}/api/explore", self.url))
                .query(&[("context", context), ("q", "co.anilist://anime/9999")])
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(page["rows"], json!([]), "{context}");
            assert!(page["error"].is_null());
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
