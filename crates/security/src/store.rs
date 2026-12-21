use arlott_application::security::{Namespace, ProtectedStore, StoreError};
use secrecy::{ExposeSecret, SecretString};

/// No plaintext or in-memory fallback is used when the native store is unavailable.
#[derive(Default)]
pub struct OsStore;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
impl OsStore {
    fn entry(namespace: Namespace, key: &str) -> Result<keyring::Entry, StoreError> {
        if !crate::valid_digest(key) {
            return Err(StoreError::InvalidEntry);
        }
        let service = match namespace {
            Namespace::TrustGrant => "org.arlott.trust.v1",
            Namespace::Credential => "org.arlott.credential.v1",
        };
        keyring::Entry::new(service, key).map_err(|_| StoreError::Unavailable)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
impl ProtectedStore for OsStore {
    fn read(&self, namespace: Namespace, key: &str) -> Result<Option<SecretString>, StoreError> {
        match Self::entry(namespace, key)?.get_password() {
            Ok(secret) => Ok(Some(SecretString::from(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(StoreError::Unavailable),
        }
    }

    fn write(
        &self,
        namespace: Namespace,
        key: &str,
        value: &SecretString,
    ) -> Result<(), StoreError> {
        Self::entry(namespace, key)?
            .set_password(value.expose_secret())
            .map_err(|_| StoreError::Unavailable)
    }

    fn delete(&self, namespace: Namespace, key: &str) -> Result<(), StoreError> {
        match Self::entry(namespace, key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(StoreError::Unavailable),
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
impl ProtectedStore for OsStore {
    fn read(&self, _: Namespace, _: &str) -> Result<Option<SecretString>, StoreError> {
        Err(StoreError::Unavailable)
    }
    fn write(&self, _: Namespace, _: &str, _: &SecretString) -> Result<(), StoreError> {
        Err(StoreError::Unavailable)
    }
    fn delete(&self, _: Namespace, _: &str) -> Result<(), StoreError> {
        Err(StoreError::Unavailable)
    }
}
