//! Local trust manifests, protected grants, credential binding and output redaction.

mod credentials;
mod manifest;
mod redaction;
mod store;

pub use credentials::{CredentialBinding, EnvCredential, resolve_credential};
pub use manifest::{
    Capability, Manifest, ManifestInput, ObservedFile, VerifiedManifest, authorize, capture, grant,
    revoke,
};
pub use redaction::Redactor;
pub use store::OsStore;

use arlott_application::security::StoreError;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SecurityError {
    #[error("the manifest input is invalid")]
    InvalidManifest,
    #[error("an input is outside the reviewed worktree")]
    OutsideWorktree,
    #[error("could not read a bounded regular executable, script or dependency")]
    ReadInput,
    #[error("a reviewed path changed while the manifest was read")]
    ChangedInput,
    #[error("the supplied digest differs from the current manifest")]
    DigestMismatch,
    #[error("the trust operation was cancelled")]
    Cancelled,
    #[error("the manifest has no external trust grant")]
    MissingGrant,
    #[error("the trust grant has expired")]
    ExpiredGrant,
    #[error("the protected credential store is unavailable")]
    StoreUnavailable,
    #[error("the protected store entry is invalid")]
    InvalidStorage,
    #[error("the credential reference or destination is invalid")]
    InvalidCredential,
    #[error("the credential is unavailable for this destination")]
    MissingCredential,
}

impl From<StoreError> for SecurityError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Unavailable => Self::StoreUnavailable,
            StoreError::InvalidEntry => Self::InvalidStorage,
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut digest = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut digest, "{byte:02x}");
    }
    digest
}

fn digest(value: &[u8]) -> String {
    hex(&Sha256::digest(value))
}

fn opaque_key(fields: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for field in fields {
        hasher.update((field.len() as u64).to_be_bytes());
        hasher.update(field);
    }
    hex(&hasher.finalize())
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn env_name(value: &str) -> bool {
    value.starts_with(|ch: char| ch.is_ascii_uppercase() || ch == '_')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}
