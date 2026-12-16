use anyhow::{Context, Result};
use keyring::{Entry, Error as KeyringError};

const SERVICE_NAME: &str = "WinDive";

pub struct SecretStore;

impl SecretStore {
    /// Stores a secret in Windows Credential Manager under service `"WinDive"`.
    pub fn set_secret(key: &str, value: &str) -> Result<()> {
        let entry = Entry::new(SERVICE_NAME, key)
            .with_context(|| format!("Failed to open keyring entry for '{key}'"))?;
        entry
            .set_password(value)
            .with_context(|| format!("Failed to store secret for '{key}'"))?;
        Ok(())
    }

    /// Retrieves a secret from Windows Credential Manager, returning `Ok(None)` if absent.
    pub fn get_secret(key: &str) -> Result<Option<String>> {
        let entry = Entry::new(SERVICE_NAME, key)
            .with_context(|| format!("Failed to open keyring entry for '{key}'"))?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(err) => Err(err).with_context(|| format!("Failed to read secret for '{key}'")),
        }
    }

    /// Deletes a secret from Windows Credential Manager. Succeeds if the entry does not exist.
    pub fn delete_secret(key: &str) -> Result<()> {
        let entry = Entry::new(SERVICE_NAME, key)
            .with_context(|| format!("Failed to open keyring entry for '{key}'"))?;
        match entry.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(err) => Err(err).with_context(|| format!("Failed to delete secret for '{key}'")),
        }
    }

    /// Returns `true` if a secret exists for `key` in Windows Credential Manager.
    pub fn has_secret(key: &str) -> bool {
        matches!(Self::get_secret(key), Ok(Some(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_store_roundtrip_and_delete() {
        let test_key = "windive_unit_test_secret_key";
        let _ = SecretStore::delete_secret(test_key);
        assert!(!SecretStore::has_secret(test_key));

        SecretStore::set_secret(test_key, "s3cr3t_value").unwrap();
        assert!(SecretStore::has_secret(test_key));
        assert_eq!(
            SecretStore::get_secret(test_key).unwrap().as_deref(),
            Some("s3cr3t_value")
        );

        SecretStore::delete_secret(test_key).unwrap();
        assert!(!SecretStore::has_secret(test_key));
        assert_eq!(SecretStore::get_secret(test_key).unwrap(), None);
    }
}
