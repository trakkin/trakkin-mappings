use anyhow::{Result, anyhow};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use hkdf::Hkdf;
use sha2::Sha256;

const KEY_CONTEXT: &[u8] = b"trakkin-mappings-web github token seal";
const NONCE: usize = 24;

#[derive(Clone, Copy)]
pub(super) enum Purpose {
    SignIn,
    Refresh,
}

pub(crate) struct Seal(XChaCha20Poly1305);

impl Purpose {
    fn context(self, session: &str) -> String {
        let purpose = match self {
            Self::SignIn => "sign-in",
            Self::Refresh => "refresh",
        };
        format!("{purpose}:{session}")
    }
}

impl Seal {
    pub(super) fn derive(secret: &str) -> Self {
        let mut key = [0; 32];
        Hkdf::<Sha256>::new(None, secret.as_bytes())
            .expand(KEY_CONTEXT, &mut key)
            .expect("32 bytes is a valid HKDF-SHA256 output length");
        Self(XChaCha20Poly1305::new_from_slice(&key).expect("32-byte key"))
    }

    pub(super) fn seal(&self, purpose: Purpose, session: &str, token: &str) -> Result<Vec<u8>> {
        let mut nonce = [0; NONCE];
        getrandom::fill(&mut nonce).map_err(|error| anyhow!("{error}"))?;
        let context = purpose.context(session);
        let sealed = self
            .0
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: token.as_bytes(),
                    aad: context.as_bytes(),
                },
            )
            .map_err(|_| anyhow!("Token encryption failed"))?;
        Ok([nonce.as_slice(), &sealed].concat())
    }

    pub(super) fn open(&self, purpose: Purpose, session: &str, sealed: &[u8]) -> Option<String> {
        let (nonce, sealed) = sealed.split_at_checked(NONCE)?;
        let nonce: [u8; NONCE] = nonce.try_into().ok()?;
        let context = purpose.context(session);
        let token = self
            .0
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: sealed,
                    aad: context.as_bytes(),
                },
            )
            .ok()?;
        String::from_utf8(token).ok()
    }
}
