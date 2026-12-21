use crate::{SecurityError, env_name, opaque_key};
use arlott_application::security::{Namespace, ProtectedStore};
use secrecy::{ExposeSecret, SecretString};
use url::Url;

#[derive(Clone, Eq, PartialEq)]
pub struct CredentialBinding {
    endpoint: String,
    repository: String,
    principal: String,
    purpose: String,
}

impl CredentialBinding {
    pub fn create(
        endpoint: &str,
        repository: &str,
        principal: &str,
        purpose: &str,
    ) -> Result<Self, SecurityError> {
        let endpoint = Url::parse(endpoint).map_err(|_| SecurityError::InvalidCredential)?;
        if endpoint.scheme() != "https"
            || endpoint.host().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || [repository, principal, purpose]
                .into_iter()
                .any(|part| part.trim().is_empty() || part.contains(char::is_control))
        {
            return Err(SecurityError::InvalidCredential);
        }
        Ok(Self {
            endpoint: endpoint.to_string(),
            repository: repository.into(),
            principal: principal.into(),
            purpose: purpose.into(),
        })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn key(&self) -> String {
        opaque_key(&[
            &self.endpoint,
            &self.repository,
            &self.principal,
            &self.purpose,
        ])
    }
}

/// Explicit permission to resolve one named environment credential for a bound destination.
pub struct EnvCredential<'a> {
    pub(crate) name: &'a str,
    binding: &'a CredentialBinding,
}

impl<'a> EnvCredential<'a> {
    pub fn create(name: &'a str, binding: &'a CredentialBinding) -> Result<Self, SecurityError> {
        if !env_name(name) {
            return Err(SecurityError::InvalidCredential);
        }
        Ok(Self { name, binding })
    }
}

pub fn resolve_credential(
    store: &impl ProtectedStore,
    destination: &CredentialBinding,
    env: Option<&EnvCredential<'_>>,
    read_env: impl FnOnce(&str) -> Option<SecretString>,
) -> Result<SecretString, SecurityError> {
    let secret = match env {
        Some(reference) if reference.binding == destination => read_env(reference.name),
        Some(_) => return Err(SecurityError::InvalidCredential),
        None => store.read(Namespace::Credential, &destination.key())?,
    };
    secret
        .filter(|secret| !secret.expose_secret().is_empty())
        .ok_or(SecurityError::MissingCredential)
}
