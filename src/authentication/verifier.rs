use crate::configuration::CognitoSettings;
use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use std::{
    collections::HashMap,
    ops::Deref,
    sync::RwLock,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use uuid::Uuid;

/// Minimum time between JWKS fetches, so that made-up `kid`s can't flood the identity provider.
const JWKS_REFRESH_COOLDOWN: Duration = Duration::from_secs(60);
/// Shorter cooldown after a failed fetch, to recover quickly from transient errors.
const JWKS_RETRY_COOLDOWN: Duration = Duration::from_secs(1);
const JWKS_FETCH_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Copy, Clone, Debug)]
pub struct UserId(Uuid);

impl std::fmt::Display for UserId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Deref for UserId {
    type Target = Uuid;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(thiserror::Error, Debug)]
pub enum AuthError {
    #[error("Failed to decode token header: {0}")]
    MalformedHeader(#[source] jsonwebtoken::errors::Error),
    #[error("No 'kid' found in token header")]
    MissingKid,
    #[error("No signing key found for kid: {0}")]
    UnknownKid(String),
    #[error("Failed to fetch JWKS: {0}")]
    JwksFetch(String),
    #[error("Invalid token: {0}")]
    InvalidToken(#[source] jsonwebtoken::errors::Error),
    #[error("Token is not an ID token")]
    NotAnIdToken,
    #[error("Invalid user ID in token")]
    InvalidSubject,
}

#[derive(Debug, Deserialize)]
struct CognitoClaims {
    sub: String,
    token_use: String,
}

#[derive(Debug, Deserialize)]
struct JwkSet {
    keys: Vec<Jwk>,
}

#[derive(Debug, Deserialize)]
struct Jwk {
    kid: String,
    n: String,
    e: String,
}

pub struct JwtVerifier {
    jwks_url: String,
    validation: Validation,
    http_client: reqwest::Client,
    keys: RwLock<HashMap<String, DecodingKey>>,
    /// When the JWKS may be fetched again. Held locked during a fetch, so that concurrent
    /// requests wait for its result instead of being rejected.
    next_jwks_fetch: Mutex<Option<Instant>>,
}

impl JwtVerifier {
    pub fn new(settings: &CognitoSettings) -> Self {
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_audience(std::slice::from_ref(&settings.user_pool_client_id));
        validation.set_issuer(&[settings.issuer()]);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);

        let http_client = reqwest::Client::builder()
            .timeout(JWKS_FETCH_TIMEOUT)
            .build()
            .expect("Failed to build JWKS HTTP client");

        Self {
            jwks_url: settings.jwks_url(),
            validation,
            http_client,
            keys: RwLock::new(HashMap::new()),
            next_jwks_fetch: Mutex::new(None),
        }
    }

    pub async fn verify(&self, token: &str) -> Result<UserId, AuthError> {
        let header = decode_header(token).map_err(AuthError::MalformedHeader)?;
        let kid = header.kid.ok_or(AuthError::MissingKid)?;
        let key = self.decoding_key(&kid).await?;

        let token_data = decode::<CognitoClaims>(token, &key, &self.validation)
            .map_err(AuthError::InvalidToken)?;

        if token_data.claims.token_use != "id" {
            return Err(AuthError::NotAnIdToken);
        }

        Uuid::parse_str(&token_data.claims.sub)
            .map(UserId)
            .map_err(|_| AuthError::InvalidSubject)
    }

    async fn decoding_key(&self, kid: &str) -> Result<DecodingKey, AuthError> {
        if let Some(key) = self.cached_key(kid) {
            return Ok(key);
        }

        let mut next_fetch = self.next_jwks_fetch.lock().await;

        // Another request may have fetched the key while this one waited for the lock.
        if let Some(key) = self.cached_key(kid) {
            return Ok(key);
        }

        if next_fetch.is_none_or(|t| Instant::now() >= t) {
            let result = self.refresh_keys().await;
            let cooldown = match result {
                Ok(()) => JWKS_REFRESH_COOLDOWN,
                Err(_) => JWKS_RETRY_COOLDOWN,
            };
            *next_fetch = Some(Instant::now() + cooldown);
            result?;
        }

        self.cached_key(kid)
            .ok_or_else(|| AuthError::UnknownKid(kid.to_string()))
    }

    fn cached_key(&self, kid: &str) -> Option<DecodingKey> {
        self.keys.read().unwrap().get(kid).cloned()
    }

    async fn refresh_keys(&self) -> Result<(), AuthError> {
        let jwk_set: JwkSet = self
            .http_client
            .get(&self.jwks_url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| AuthError::JwksFetch(e.to_string()))?
            .json()
            .await
            .map_err(|e| AuthError::JwksFetch(e.to_string()))?;

        let keys = jwk_set
            .keys
            .into_iter()
            .filter_map(|jwk| {
                DecodingKey::from_rsa_components(&jwk.n, &jwk.e)
                    .ok()
                    .map(|key| (jwk.kid, key))
            })
            .collect();

        *self.keys.write().unwrap() = keys;
        Ok(())
    }
}
