use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use anyhow::Result;
use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::net::TcpListener;

use crate::github::{Api, PullStatus, Repository};

const MAINTAINER_ID: i64 = 54410649;
const MAINTAINER: &str = "eliasbenb";

#[derive(Default)]
pub(crate) struct Fixture {
    pub(crate) commits: Vec<Value>,
    pub(crate) trees: Vec<Value>,
    pub(crate) refs: BTreeMap<String, String>,
    pub(crate) pulls: BTreeMap<i64, Pull>,
    pub(crate) reject_push: bool,
    pub(crate) interrupt: Option<&'static str>,
}

pub(crate) struct Pull {
    pub(crate) branch: String,
    pub(crate) head: String,
    base: String,
    pub(crate) state: &'static str,
    pub(crate) review: Option<&'static str>,
}

#[derive(Clone)]
struct Server {
    repository: Repository,
    fixture: Arc<Mutex<Fixture>>,
}

impl Fixture {
    pub(crate) async fn start(
        pool: &PgPool,
        repository: Repository,
    ) -> Result<(Api, Arc<Mutex<Self>>)> {
        let fixture = Arc::new(Mutex::new(Self::restore(pool).await?));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let router = Router::new().fallback(request).with_state(Server {
            repository: repository.clone(),
            fixture: fixture.clone(),
        });
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Ok((Api::new(&base, repository)?, fixture))
    }

    async fn restore(pool: &PgPool) -> Result<Self> {
        let mut fixture = Self::default();
        let saved: Vec<(i64, String, String, String, PullStatus)> = sqlx::query_as(
            "SELECT pull_number, branch, commit_id, base_branch, status
             FROM mappings_web.current_submission WHERE delivered",
        )
        .fetch_all(pool)
        .await?;
        for (number, branch, head, base, status) in saved {
            let (state, review) = match status {
                PullStatus::Closed => ("CLOSED", None),
                PullStatus::Merged => ("MERGED", None),
                PullStatus::Approved => ("OPEN", Some("APPROVED")),
                PullStatus::ChangesRequested => ("OPEN", Some("CHANGES_REQUESTED")),
                _ => ("OPEN", None),
            };
            fixture.refs.insert(branch.clone(), head.clone());
            fixture.pulls.insert(
                number,
                Pull {
                    branch,
                    head,
                    base,
                    state,
                    review,
                },
            );
        }
        Ok(fixture)
    }

    fn advance(&mut self, branch: &str, head: &str) {
        self.refs.insert(branch.into(), head.into());
        for pull in self.pulls.values_mut().filter(|p| p.branch == branch) {
            pull.head = head.into();
            pull.review = None;
        }
    }

    fn open(&mut self, branch: &str, base: &str) -> (i64, &Pull) {
        let number = self.pulls.last_key_value().map_or(1, |(n, _)| n + 1);
        let pull = Pull {
            branch: branch.into(),
            head: self.refs[branch].clone(),
            base: base.into(),
            state: "OPEN",
            review: None,
        };
        self.pulls.insert(number, pull);
        (number, &self.pulls[&number])
    }
}

impl Pull {
    fn rest(&self, repo: &str, number: i64) -> Value {
        json!({
            "number": number,
            "user": {"id": 300},
            "base": {"ref": self.base},
            "head": {"ref": self.branch, "sha": self.head, "repo": {"full_name": repo}},
        })
    }

    fn graphql(&self, repo: &str) -> Value {
        json!({
            "headRefName": self.branch,
            "headRefOid": self.head,
            "headRepository": {"nameWithOwner": repo},
            "baseRefName": self.base,
            "state": self.state,
            "reviewDecision": self.review,
        })
    }
}

fn record(objects: &mut Vec<Value>, body: Value) -> Value {
    let digest = Sha256::digest(body.to_string());
    objects.push(body);
    json!({"sha": hex::encode(&digest[..20])})
}

async fn request(
    State(server): State<Server>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Json<Value>, StatusCode> {
    let repo = server.repository.as_str();
    let path = uri
        .path()
        .strip_prefix(&format!("/repos/{repo}"))
        .unwrap_or(uri.path());
    let token = headers.get("authorization").and_then(|s| s.to_str().ok());
    let authorized = match path {
        "/user" | "" => token == Some("Bearer local-fixture"),
        "/app" | "/app/installations/123/access_tokens" => token
            .is_some_and(|token| token.starts_with("Bearer eyJ") && token.split('.').count() == 3),
        _ => token == Some("Bearer installation-token"),
    };
    if !authorized {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let body: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?
    };
    let mut fixture = server.fixture.lock().unwrap();
    let result = match (method, path) {
        (Method::GET, "/user") => json!({"id": MAINTAINER_ID, "login": MAINTAINER}),
        (Method::GET, "") => json!({"permissions": {"admin": true}}),
        (Method::GET, "/app") => json!({"slug": "mappings"}),
        (Method::POST, "/app/installations/123/access_tokens") => {
            assert_eq!(
                body["repositories"],
                json!([repo.split_once('/').unwrap().1])
            );
            assert_eq!(
                body["permissions"],
                json!({"contents": "write", "pull_requests": "write"})
            );
            json!({"token": "installation-token"})
        }
        (Method::GET, "/users/mappings%5Bbot%5D") => json!({"login": "mappings[bot]", "id": 300}),
        (Method::POST, "/git/trees") => record(&mut fixture.trees, body),
        (Method::POST, "/git/commits") => record(&mut fixture.commits, body),
        (Method::GET, path) if path.starts_with("/git/ref/heads/") => {
            let branch = &path["/git/ref/heads/".len()..];
            let sha = fixture.refs.get(branch).ok_or(StatusCode::NOT_FOUND)?;
            json!({"object": {"sha": sha}})
        }
        (Method::POST, "/git/refs") => {
            let branch = body["ref"]
                .as_str()
                .unwrap()
                .strip_prefix("refs/heads/")
                .unwrap();
            if fixture.refs.contains_key(branch) {
                return Err(StatusCode::CONFLICT);
            }
            fixture
                .refs
                .insert(branch.into(), body["sha"].as_str().unwrap().into());
            body
        }
        (Method::PATCH, path) if path.starts_with("/git/refs/heads/") => {
            assert_eq!(body["force"], false);
            if fixture.reject_push {
                return Err(StatusCode::CONFLICT);
            }
            fixture.advance(
                &path["/git/refs/heads/".len()..],
                body["sha"].as_str().unwrap(),
            );
            body
        }
        (Method::GET, "/pulls") => {
            let head = url::form_urlencoded::parse(uri.query().unwrap().as_bytes())
                .find(|(k, _)| k == "head")
                .unwrap()
                .1;
            let branch = head.split_once(':').unwrap().1;
            Value::Array(
                fixture
                    .pulls
                    .iter()
                    .filter(|(_, p)| p.branch == branch)
                    .map(|(number, pull)| pull.rest(repo, *number))
                    .collect(),
            )
        }
        (Method::POST, "/pulls") => {
            let (number, pull) = fixture.open(
                body["head"].as_str().unwrap(),
                body["base"].as_str().unwrap(),
            );
            pull.rest(repo, number)
        }
        (Method::PATCH, path) if path.starts_with("/pulls/") => {
            let number = path["/pulls/".len()..].parse::<i64>().unwrap();
            assert_eq!(body["state"], "closed");
            let pull = fixture.pulls.get_mut(&number).unwrap();
            pull.state = "CLOSED";
            pull.rest(repo, number)
        }
        (Method::POST, "/graphql") => {
            let number = body["variables"]["number"].as_i64().unwrap();
            let pull = fixture.pulls.get(&number).map(|p| p.graphql(repo));
            json!({"data": {"repository": {"pullRequest": pull}}})
        }
        _ => return Err(StatusCode::NOT_FOUND),
    };
    if !result.is_array() && fixture.interrupt == Some(path) {
        fixture.interrupt = None;
        return Err(StatusCode::BAD_GATEWAY);
    }
    Ok(Json(result))
}
