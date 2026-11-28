//! Authentication failures are distinct from permission, transport and rate-limit errors.
use std::fmt;

pub const SIGN_IN_AGAIN: &str = "Your Nord sign-in has expired or been revoked. Sign in again in Account to resume VPN and Meshnet.";

#[derive(Debug)]
pub struct AuthenticationRejected;
impl fmt::Display for AuthenticationRejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(SIGN_IN_AGAIN)
    }
}
impl std::error::Error for AuthenticationRejected {}

pub fn rejected(error: &anyhow::Error) -> bool {
    error.downcast_ref::<AuthenticationRejected>().is_some()
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
