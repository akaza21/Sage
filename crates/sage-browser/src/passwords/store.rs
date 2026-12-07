use std::path::Path;

use sage_workbench_store::{CredentialDb, CredentialDbError, CredentialTransaction};
use serde::Serialize;
use uuid::Uuid;

use super::{
    Cancellation, VaultError, VaultResult,
    cipher::{Binding, VaultKey},
    secret::Secret,
};

pub(crate) const MAX_LISTED: u32 = 200;
pub(crate) const MAX_STORED: u32 = 50_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialSummary {
    pub id: String,
    pub origin: String,
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialPage {
    pub total: u32,
    pub matching: u32,
    pub entries: Vec<CredentialSummary>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Source {
    Csv,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Self::Csv => "csv",
        }
    }
}

pub(crate) struct NewCredential {
    pub origin: String,
    pub username: String,
    pub password: Secret,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeCounts {
    pub added: u32,
    pub updated: u32,
    pub unchanged: u32,
}

pub(crate) struct Store(CredentialDb);

fn opened(result: Result<CredentialDb, CredentialDbError>) -> VaultResult<Store> {
    match result {
        Ok(db) => Ok(Store(db)),
        Err(CredentialDbError::NewerVersion) => Err(VaultError::Invalid(
            "Saved passwords were written by a newer version of Sage.",
        )),
        Err(error) => Err(error.into()),
    }
}

impl Store {
    pub(crate) fn open(path: &Path) -> VaultResult<Self> {
        opened(CredentialDb::open(path))
    }

    #[cfg(test)]
    pub(crate) fn in_memory() -> VaultResult<Self> {
        opened(CredentialDb::in_memory())
    }

    pub(crate) fn is_empty(&self) -> VaultResult<bool> {
        Ok(self.0.is_empty()?)
    }

    pub(crate) fn page(&self, query: &str) -> VaultResult<CredentialPage> {
        let needle = query.trim().to_ascii_lowercase();
        let page = self.0.page(&needle, MAX_LISTED)?;
        Ok(CredentialPage {
            total: page.total,
            matching: page.matching,
            entries: page
                .entries
                .into_iter()
                .map(|row| CredentialSummary {
                    id: row.id,
                    origin: row.origin,
                    username: row.username,
                })
                .collect(),
        })
    }

    pub(crate) fn contains(&self, id: &str) -> VaultResult<bool> {
        Ok(self.0.contains(id)?)
    }

    pub(crate) fn password(&self, key: &VaultKey, id: &str) -> VaultResult<Secret> {
        let (origin, username, sealed) = self.0.sealed(id)?.ok_or(VaultError::NotFound)?;
        key.open(
            &Binding {
                id,
                origin: &origin,
                username: &username,
            },
            &sealed,
        )
    }

    pub(crate) fn merge(
        &mut self,
        key: &VaultKey,
        source: Source,
        credentials: &[NewCredential],
        cancel: &impl Cancellation,
    ) -> VaultResult<MergeCounts> {
        let transaction = self.0.transaction()?;
        let mut counts = MergeCounts::default();
        for credential in credentials {
            if cancel.cancelled() {
                return Err(VaultError::Cancelled);
            }
            let existing = transaction.find(&credential.origin, &credential.username)?;
            match existing {
                Some((id, sealed)) => {
                    let binding = Binding {
                        id: &id,
                        origin: &credential.origin,
                        username: &credential.username,
                    };
                    if key.open(&binding, &sealed)?.expose() == credential.password.expose() {
                        counts.unchanged += 1;
                        continue;
                    }
                    write_password(&transaction, key, &binding, &credential.password)?;
                    counts.updated += 1;
                }
                None => {
                    let id = Uuid::new_v4().to_string();
                    let binding = Binding {
                        id: &id,
                        origin: &credential.origin,
                        username: &credential.username,
                    };
                    let sealed = key.seal(&binding, &credential.password)?;
                    transaction.insert(
                        &id,
                        &credential.origin,
                        &credential.username,
                        &sealed,
                        source.as_str(),
                    )?;
                    counts.added += 1;
                }
            }
        }
        if transaction.count()? > MAX_STORED {
            return Err(VaultError::Import(
                "Sage keeps at most 50,000 saved passwords, and this import would pass that.",
            ));
        }
        cancel.commit(|| {
            transaction.commit()?;
            Ok(())
        })?;
        Ok(counts)
    }

    pub(crate) fn update(
        &mut self,
        key: &VaultKey,
        id: &str,
        username: &str,
        password: Option<&Secret>,
    ) -> VaultResult<()> {
        let current = match password {
            Some(_) => None,
            None => Some(self.password(key, id)?),
        };
        let origin = self.0.origin(id)?;
        let transaction = self.0.transaction()?;
        if transaction.username_taken(&origin, username, id)? {
            return Err(VaultError::Duplicate);
        }
        transaction.set_username(id, username)?;
        write_password(
            &transaction,
            key,
            &Binding {
                id,
                origin: &origin,
                username,
            },
            password.or(current.as_ref()).ok_or(VaultError::NotFound)?,
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn delete(&self, id: &str) -> VaultResult<()> {
        if self.0.delete(id)? {
            Ok(())
        } else {
            Err(VaultError::NotFound)
        }
    }

    pub(crate) fn delete_all(&self) -> VaultResult<()> {
        Ok(self.0.delete_all()?)
    }
}

fn write_password(
    transaction: &CredentialTransaction<'_>,
    key: &VaultKey,
    binding: &Binding<'_>,
    password: &Secret,
) -> VaultResult<()> {
    let sealed = key.seal(binding, password)?;
    Ok(transaction.set_password(binding.id, &sealed)?)
}
