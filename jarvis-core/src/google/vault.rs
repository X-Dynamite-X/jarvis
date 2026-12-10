//! The Google refresh token, in the system keyring (Secret Service) and nowhere else.
//!
//! Items are found by the attributes Python's `keyring` writes (`service`, `username`),
//! so a connection made by the Python Jarvis is used as it is.

use std::collections::HashMap;

use secret_service::{EncryptionType, SecretService};

use super::GoogleError;

const ACCOUNT: &str = "refresh_token";

#[derive(Clone)]
pub struct TokenVault {
    service: String,
}

impl TokenVault {
    pub fn new(service: &str) -> Self {
        Self { service: service.into() }
    }

    fn attributes(&self) -> HashMap<&str, &str> {
        HashMap::from([("service", self.service.as_str()), ("username", ACCOUNT)])
    }

    async fn connect() -> Result<SecretService<'static>, GoogleError> {
        SecretService::connect(EncryptionType::Dh)
            .await
            .map_err(|_| GoogleError::new("no secure system keyring is available"))
    }

    /// The token, or "" when there is none.
    pub async fn get(&self) -> Result<String, GoogleError> {
        let keyring = Self::connect().await?;
        let found = keyring.search_items(self.attributes()).await.map_err(GoogleError::keyring)?;
        let item = match (found.unlocked.first(), found.locked.first()) {
            (Some(item), _) => item,
            (None, Some(item)) => {
                item.unlock().await.map_err(GoogleError::keyring)?;
                item
            }
            (None, None) => return Ok(String::new()),
        };
        let secret = item.get_secret().await.map_err(GoogleError::keyring)?;
        Ok(String::from_utf8_lossy(&secret).into_owned())
    }

    pub async fn set(&self, token: &str) -> Result<(), GoogleError> {
        let keyring = Self::connect().await?;
        let collection = keyring.get_default_collection().await.map_err(GoogleError::keyring)?;
        if collection.is_locked().await.unwrap_or(false) {
            collection.unlock().await.map_err(GoogleError::keyring)?;
        }
        let mut attributes = self.attributes();
        attributes.insert("application", "jarvis");
        let label = format!("Password for '{ACCOUNT}' on '{}'", self.service);
        collection
            .create_item(&label, attributes, token.as_bytes(), true, "text/plain")
            .await
            .map_err(GoogleError::keyring)?;
        Ok(())
    }

    pub async fn clear(&self) -> Result<(), GoogleError> {
        let keyring = Self::connect().await?;
        let found = keyring.search_items(self.attributes()).await.map_err(GoogleError::keyring)?;
        for item in found.unlocked.iter().chain(found.locked.iter()) {
            item.delete().await.map_err(GoogleError::keyring)?;
        }
        Ok(())
    }
}
