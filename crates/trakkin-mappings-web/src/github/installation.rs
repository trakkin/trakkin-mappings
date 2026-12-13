use std::{
    env,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail, ensure};
use aws_lc_rs::{
    hmac,
    rand::SystemRandom,
    signature::{RSA_PKCS1_SHA256, RsaKeyPair},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Method;
use rustls_pki_types::{PrivateKeyDer, pem::PemObject};
use serde_json::json;
use tokio::sync::Mutex;

use super::{Api, ApiError};
use crate::response::{WebError, WebResult};

const TOKEN_LIFETIME: Duration = Duration::from_secs(55 * 60);

pub(crate) struct Installation {
    pub(crate) id: i64,
    app_id: i64,
    key: RsaKeyPair,
    webhook: hmac::Key,
    cached: Mutex<Option<(Instant, Access)>>,
}

#[derive(Clone)]
pub(super) struct Access {
    pub(super) token: String,
    pub(super) login: String,
    pub(super) id: i64,
}

impl Installation {
    pub(super) fn from_env() -> Result<Self> {
        let setting = |name: &str| {
            let variable = format!("TRAKKIN_MAPPINGS_WEB_GITHUB_{name}");
            env::var(&variable)
                .ok()
                .filter(|s| !s.trim().is_empty())
                .with_context(|| format!("{variable} is required"))
        };
        let id = setting("INSTALLATION_ID")?.parse()?;
        let app = setting("APP_ID")?.parse()?;
        ensure!(
            id > 0 && app > 0,
            "GitHub App and installation IDs must be positive"
        );
        let pem = PrivateKeyDer::from_pem_file(setting("PRIVATE_KEY_FILE")?)
            .context("Cannot read the GitHub App private key")?;
        let key = match pem {
            PrivateKeyDer::Pkcs1(key) => RsaKeyPair::from_der(key.secret_pkcs1_der()),
            PrivateKeyDer::Pkcs8(key) => RsaKeyPair::from_pkcs8(key.secret_pkcs8_der()),
            _ => bail!("Expected an RSA private key for the GitHub App"),
        }
        .map_err(|_| anyhow::anyhow!("Invalid GitHub App private key"))?;
        Ok(Self {
            id,
            app_id: app,
            key,
            webhook: hmac::Key::new(hmac::HMAC_SHA256, setting("WEBHOOK_SECRET")?.as_bytes()),
            cached: Mutex::default(),
        })
    }

    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn testing() -> Self {
        Self {
            id: 123,
            app_id: 42,
            key: RsaKeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048).unwrap(),
            webhook: hmac::Key::new(hmac::HMAC_SHA256, b"fixture-secret"),
            cached: Mutex::default(),
        }
    }

    pub(crate) fn verify(&self, signature: &str, body: &[u8]) -> bool {
        signature
            .strip_prefix("sha256=")
            .and_then(|hex| hex::decode(hex).ok())
            .is_some_and(|tag| hmac::verify(&self.webhook, body, &tag).is_ok())
    }

    pub(super) async fn access(&self, api: &Api) -> WebResult<Access> {
        let mut cache = self.cached.lock().await;
        if let Some((until, access)) = &*cache
            && *until > Instant::now()
        {
            return Ok(access.clone());
        }
        let access = self.authenticate(api).await?;
        *cache = Some((Instant::now() + TOKEN_LIFETIME, access.clone()));
        Ok(access)
    }

    async fn authenticate(&self, api: &Api) -> WebResult<Access> {
        let jwt = self.jwt()?;
        let app = api.required(Method::GET, "/app", &jwt, None).await?;
        let slug = app["slug"]
            .as_str()
            .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
            .ok_or(ApiError::Unreadable)?;
        let login = format!("{slug}[bot]");
        let (_, name) = api.repository.parts();
        let permissions = json!({
            "repositories": [name],
            "permissions": {"contents": "write", "pull_requests": "write"},
        });
        let grant = api
            .required(
                Method::POST,
                &format!("/app/installations/{}/access_tokens", self.id),
                &jwt,
                Some(&permissions),
            )
            .await?;
        let token = grant["token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(ApiError::Unreadable)?
            .to_owned();
        let bot = api
            .required(
                Method::GET,
                &format!("/users/{slug}%5Bbot%5D"),
                &token,
                None,
            )
            .await?;
        let id = bot["id"]
            .as_i64()
            .filter(|id| *id > 0 && bot["login"] == login)
            .ok_or(ApiError::Unreadable)?;
        Ok(Access { token, login, id })
    }

    fn jwt(&self) -> WebResult<String> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        let claims = URL_SAFE_NO_PAD.encode(serde_json::to_vec(
            &json!({"iat": now - 60, "exp": now + 540, "iss": self.app_id}),
        )?);
        let message = format!("{header}.{claims}");
        let mut signature = vec![0; self.key.public_modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                message.as_bytes(),
                &mut signature,
            )
            .map_err(|_| WebError::unavailable("Could not authenticate the GitHub App."))?;
        Ok(format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::signature::{KeyPair, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};

    use super::*;

    #[test]
    fn app_token_has_short_lived_signed_claims() {
        let installation = Installation::testing();
        let jwt = installation.jwt().unwrap();
        let (message, signature) = jwt.rsplit_once('.').unwrap();
        let signature = URL_SAFE_NO_PAD.decode(signature).unwrap();
        UnparsedPublicKey::new(
            &RSA_PKCS1_2048_8192_SHA256,
            installation.key.public_key().as_ref(),
        )
        .verify(message.as_bytes(), &signature)
        .unwrap();
        let (header, claims) = message.split_once('.').unwrap();
        let decode = |s| {
            serde_json::from_slice::<serde_json::Value>(&URL_SAFE_NO_PAD.decode(s).unwrap())
                .unwrap()
        };
        assert_eq!(decode(header)["alg"], "RS256");
        let claims = decode(claims);
        assert_eq!(claims["iss"], 42);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!(claims["iat"].as_u64().unwrap() <= now);
        assert!((now + 1..=now + 600).contains(&claims["exp"].as_u64().unwrap()));
    }
}
