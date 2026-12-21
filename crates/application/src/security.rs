//! Protected storage ports shared by trust and credential handlers.

use secrecy::SecretString;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Namespace {
    TrustGrant,
    Credential,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoreError {
    Unavailable,
    InvalidEntry,
}

/// An OS-protected store. Callers use opaque identifiers instead of filesystem paths.
pub trait ProtectedStore {
    fn read(&self, namespace: Namespace, key: &str) -> Result<Option<SecretString>, StoreError>;
    fn write(
        &self,
        namespace: Namespace,
        key: &str,
        value: &SecretString,
    ) -> Result<(), StoreError>;
    fn delete(&self, namespace: Namespace, key: &str) -> Result<(), StoreError>;
}
