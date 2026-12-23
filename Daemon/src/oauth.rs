//! Renews a Nord session that an earlier version saved after a browser sign-in.
//! Never log URLs or tokens.
//!
//! All clients passed here must disable HTTP redirects (as Bootstrap's client
//! does): these requests carry private data to one fixed origin.
use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use time::{
    format_description::well_known::Rfc3339, macros::format_description, OffsetDateTime,
    PrimitiveDateTime,
};
use uuid::Uuid;

const API: &str = "https://api.nordvpn.com/v1/users";
const MAX_RESPONSE: u64 = 64 * 1024;
const MAX_TOKEN: usize = 4096;

/// Private account data returned only to the daemon's account store.
/// Do not derive Debug or Serialize or return this type in service responses.
pub struct AuthTokens {
    pub token: String,
    pub renew_token: String,
    pub expires_at_epoch: u64,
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
        expires_at_epoch,
    })
}
/// As in Nord's own client, a renewal answered with 400 or 404 also means that
/// the session is gone.
fn refused(status: u16) -> bool {
    matches!(status, 400 | 401 | 403 | 404)
}
fn request<T: Serialize, R: serde::de::DeserializeOwned>(
    client: &Client,
    path: &str,
    body: &T,
    idempotency: Uuid,
) -> Result<R> {
    let endpoint = format!("{API}/{path}");
    let response = client
        .post(&endpoint)
        .timeout(Duration::from_secs(12))
        .header("Idempotency-Key", idempotency.to_string())
        .json(body)
        .send()
        .map_err(|_| anyhow::anyhow!("Cannot reach Nord's sign-in service"))?;
    // Detect an incorrectly configured caller client without ever including its
    // redirected URL, response body or private request body in diagnostics.
    if response.url().as_str() != endpoint {
        bail!("Nord sign-in redirects are not allowed for private API requests");
    }
    let status = response.status();
    if !status.is_success() {
        if refused(status.as_u16()) {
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
        idempotency_key,
    )?;
    validated_tokens(response, now_epoch()?)
}

#[cfg(test)]
#[path = "oauth_tests.rs"]
mod tests;
