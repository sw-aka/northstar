//! Nord's browser authorization flow. Keep this object in daemon memory; only
//! the authorization URI is returned to the app. Never log URLs or tokens.
//!
//! All clients passed here must disable HTTP redirects (as Bootstrap's client
//! does): authorization/token requests carry private data to one fixed origin.
use anyhow::{bail, Context, Result};
use reqwest::{blocking::Client, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use time::{
    format_description::well_known::Rfc3339, macros::format_description, OffsetDateTime,
    PrimitiveDateTime,
};
use uuid::Uuid;

const API: &str = "https://api.nordvpn.com/v1/users";
const MAX_RESPONSE: u64 = 64 * 1024;
const MAX_URI: usize = 8192;
const MAX_TOKEN: usize = 4096;
const ATTEMPT_LIFETIME: Duration = Duration::from_secs(10 * 60);

/// Single-use pending authorization. Do not serialize, clone or derive Debug.
pub struct PendingLogin {
    pub uri: String,
    attempt: String,
    verifier: String,
    created: Instant,
}
/// Private account data returned only to the daemon's account store.
/// Do not derive Debug or Serialize or return this type in service responses.
pub struct AuthTokens {
    pub token: String,
    pub renew_token: String,
    pub expires_at: String,
    pub expires_at_epoch: u64,
}
#[derive(Serialize)]
struct LoginBody<'a> {
    challenge: &'a str,
    preferred_flow: &'static str,
    redirect_flow: &'static str,
}
#[derive(Deserialize)]
struct LoginResponse {
    attempt: String,
    redirect_uri: String,
}
#[derive(Serialize)]
struct ExchangeBody<'a> {
    attempt: &'a str,
    verifier: &'a str,
    exchange_token: &'a str,
}
#[derive(Serialize)]
struct RenewBody<'a> {
    #[serde(rename = "renewToken")]
    renew_token: &'a str,
}
#[derive(Deserialize)]
struct TokenResponse {
    token: String,
    renew_token: String,
    expires_at: String,
}

/// Generate the exact hex-encoded proof-key variant used by Nord's public Linux
/// client: 24 cryptographically random bytes -> 48-char verifier -> SHA256 hex.
fn proof_key_pair() -> Result<(String, String)> {
    let mut random = [0_u8; 24];
    if unsafe { libc::getentropy(random.as_mut_ptr().cast(), random.len()) } != 0 {
        bail!("Cannot generate a secure Nord sign-in request");
    }
    let verifier = hex(&random);
    random.fill(0);
    let challenge = hex(&Sha256::digest(verifier.as_bytes()));
    Ok((verifier, challenge))
}
fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for value in bytes {
        output.push(HEX[(value >> 4) as usize] as char);
        output.push(HEX[(value & 15) as usize] as char);
    }
    output
}
fn now_epoch() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("The system clock is invalid")?
        .as_secs())
}
fn private_hex(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_TOKEN
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn valid_opaque(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_TOKEN && value.bytes().all(|b| b.is_ascii_graphic())
}
fn clean_uri(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_URI
        && !value
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
}
fn authorization_uri(value: &str, attempt: &str) -> Result<String> {
    if !clean_uri(value)
        || value
            .split("://")
            .nth(1)
            .and_then(|v| v.split(['/', '?', '#']).next())
            .is_some_and(|authority| authority.contains('@'))
    {
        bail!("Nord returned an invalid sign-in page");
    }
    let url =
        Url::parse(value).map_err(|_| anyhow::anyhow!("Nord returned an invalid sign-in page"))?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.port_or_known_default() != Some(443)
    {
        bail!("Nord returned an invalid sign-in page");
    }
    let host = url.host_str().unwrap_or_default();
    let nord_account = host == "nordaccount.com" || host.ends_with(".nordaccount.com");
    let api_redirect =
        host == "api.nordvpn.com" && url.path() == "/v1/users/oauth/login-redirect" && {
            let pairs: Vec<_> = url.query_pairs().collect();
            pairs.len() == 1 && pairs[0].0 == "attempt" && pairs[0].1 == attempt
        };
    if !api_redirect && !nord_account {
        bail!("Nord returned a sign-in page outside its account service");
    }
    Ok(url.into())
}
fn exchange_token(callback: &str) -> Result<String> {
    if !clean_uri(callback) || !callback.starts_with("nordvpn://login?") {
        bail!("Invalid Nord sign-in callback");
    }
    let url = Url::parse(callback).map_err(|_| anyhow::anyhow!("Invalid Nord sign-in callback"))?;
    if url.scheme() != "nordvpn"
        || url.host_str() != Some("login")
        || !url.path().is_empty()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        bail!("Invalid Nord sign-in callback");
    }
    let pairs: Vec<_> = url.query_pairs().collect();
    if pairs.len() != 1 || pairs[0].0 != "exchange_token" || !valid_opaque(&pairs[0].1) {
        bail!("The Nord sign-in callback must contain one exchange token");
    }
    Ok(pairs[0].1.to_string())
}
/// Nord currently uses a UTC timestamp without an offset; RFC3339 is accepted
/// as well so an explicit timezone/fractional timestamp is never misinterpreted.
fn expiry_epoch(value: &str) -> Result<u64> {
    if value.len() > 64 {
        bail!("Nord returned an invalid session expiry");
    }
    let timestamp = if let Ok(value) = OffsetDateTime::parse(value, &Rfc3339) {
        value.unix_timestamp()
    } else {
        let format = format_description!("[year]-[month]-[day] [hour]:[minute]:[second]");
        PrimitiveDateTime::parse(value, &format)
            .map_err(|_| anyhow::anyhow!("Nord returned an invalid session expiry"))?
            .assume_utc()
            .unix_timestamp()
    };
    timestamp
        .try_into()
        .map_err(|_| anyhow::anyhow!("Nord returned an invalid session expiry"))
}
fn validated_tokens(response: TokenResponse, now: u64) -> Result<AuthTokens> {
    if !private_hex(&response.token) || !private_hex(&response.renew_token) {
        bail!("Nord returned invalid session credentials");
    }
    let expires_at_epoch = expiry_epoch(&response.expires_at)?;
    if expires_at_epoch <= now {
        bail!("Nord returned an expired session. Check the system clock and sign in again");
    }
    Ok(AuthTokens {
        token: response.token,
        renew_token: response.renew_token,
        expires_at: response.expires_at,
        expires_at_epoch,
    })
}
fn request<T: Serialize, R: serde::de::DeserializeOwned>(
    client: &Client,
    path: &str,
    body: &T,
    idempotency: Option<Uuid>,
) -> Result<R> {
    let endpoint = format!("{API}/{path}");
    let mut request = client
        .post(&endpoint)
        .timeout(Duration::from_secs(12))
        .json(body);
    if let Some(key) = idempotency {
        request = request.header("Idempotency-Key", key.to_string());
    }
    let response = request
        .send()
        .map_err(|_| anyhow::anyhow!("Cannot reach Nord's sign-in service"))?;
    // Detect an incorrectly configured caller client without ever including its
    // redirected URL, response body or private request body in diagnostics.
    if response.url().as_str() != endpoint {
        bail!("Nord sign-in redirects are not allowed for private API requests");
    }
    let status = response.status();
    if !status.is_success() {
        if matches!(status.as_u16(), 401 | 403) {
            return Err(crate::auth::AuthenticationRejected.into());
        }
        bail!("Nord sign-in service returned HTTP {}", status.as_u16());
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE)
    {
        bail!("Nord sign-in response exceeded its limit");
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Cannot read Nord's sign-in response"))?;
    if bytes.len() as u64 > MAX_RESPONSE {
        bail!("Nord sign-in response exceeded its limit");
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("Nord returned an unexpected sign-in response"))
}

pub fn begin(client: &Client) -> Result<PendingLogin> {
    let (verifier, challenge) = proof_key_pair()?;
    let response: LoginResponse = request(
        client,
        "oauth/login",
        &LoginBody {
            challenge: &challenge,
            preferred_flow: "login",
            redirect_flow: "default",
        },
        None,
    )?;
    // Official responses use UUID attempts. Reject malformed correlation data
    // rather than allowing it to influence a URL or a later credential request.
    let attempt = Uuid::parse_str(&response.attempt)
        .map_err(|_| anyhow::anyhow!("Nord returned an invalid sign-in attempt"))?;
    if attempt.is_nil() {
        bail!("Nord returned an invalid sign-in attempt");
    }
    let uri = authorization_uri(&response.redirect_uri, &response.attempt)?;
    Ok(PendingLogin {
        uri,
        attempt: response.attempt,
        verifier,
        created: Instant::now(),
    })
}
impl PendingLogin {
    pub fn expired(&self) -> bool {
        self.created.elapsed() >= ATTEMPT_LIFETIME
    }
    /// Consume this attempt on completion, including malformed/failed callbacks.
    /// A new browser attempt must be started after a failure or cancellation.
    pub fn complete(self, client: &Client, callback: &str) -> Result<AuthTokens> {
        if self.expired() {
            bail!("Nord sign-in expired. Start sign-in again");
        }
        let exchange_token = exchange_token(callback)?;
        let response: TokenResponse = request(
            client,
            "oauth/token",
            &ExchangeBody {
                attempt: &self.attempt,
                verifier: &self.verifier,
                exchange_token: &exchange_token,
            },
            None,
        )?;
        validated_tokens(response, now_epoch()?)
    }
}
/// The caller must persist this key before the request and reuse the SAME key
/// for retries of the SAME renewal token. A successful rotation and clearing of
/// the pending key must be committed atomically before any new renewal starts.
pub fn renew(client: &Client, renew_token: &str, idempotency_key: Uuid) -> Result<AuthTokens> {
    if !private_hex(renew_token) || idempotency_key.is_nil() {
        bail!("Invalid saved Nord session renewal");
    }
    let response: TokenResponse = request(
        client,
        "tokens/renew",
        &RenewBody { renew_token },
        Some(idempotency_key),
    )?;
    validated_tokens(response, now_epoch()?)
}

#[cfg(test)]
#[path = "oauth_tests.rs"]
mod tests;
