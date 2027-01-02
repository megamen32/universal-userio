//! Fixed native conversation listing over the existing admitted catalog
//! operation. The bound client owns current marker and existing title/name
//! resolution; this module neither discovers contacts nor selects a session.
use crate::{project_catalog, ReadError};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExistingCatalogScope {
    /// Opaque existing account-level catalog admission coordinate, not
    /// inferred from a history peer or a returned catalog member.
    pub account_ref: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FixedCatalogRead {
    // Constructor is private: no caller-selected operation or page expansion.
    count: u16,
}

impl FixedCatalogRead {
    pub fn count(&self) -> u16 {
        self.count
    }
    /// Existing client owns the current clock/marker.
    pub fn marker(&self) -> Option<i64> {
        None
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedCatalog {
    /// The existing catalog read supplies provider order and already-resolved
    /// title labels. The SDK projection handles its exact fields and errors.
    pub rows: Vec<Value>,
    pub titles: BTreeMap<String, String>,
}

pub trait ExistingMaxCatalogClient {
    type Error;
    fn admitted_catalog_scope(&self) -> Option<&ExistingCatalogScope>;
    /// One established logical catalog read. Any original participant-name
    /// resolution belongs to this bound client, not a new native contact API.
    fn ordinary_catalog(
        &mut self,
        request: &FixedCatalogRead,
    ) -> Result<ResolvedCatalog, Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum BoundCatalogError<E> {
    Unbound,
    ScopeMismatch,
    Transport(E),
}

pub struct MaxBoundCatalog<'a, C> {
    client: &'a mut C,
    scope: ExistingCatalogScope,
}

impl<'a, C: ExistingMaxCatalogClient> MaxBoundCatalog<'a, C> {
    pub fn from_existing(client: Option<&'a mut C>) -> Option<Self> {
        let client = client?;
        let scope = client.admitted_catalog_scope()?.clone();
        if scope.account_ref.is_empty() {
            return None;
        }
        Some(Self { client, scope })
    }

    pub fn list(&mut self) -> Result<Vec<Value>, ReadError<BoundCatalogError<C::Error>>> {
        match self.client.admitted_catalog_scope() {
            None => return Err(ReadError::Transport(BoundCatalogError::Unbound)),
            Some(current) if current != &self.scope => {
                return Err(ReadError::Transport(BoundCatalogError::ScopeMismatch))
            }
            Some(_) => {}
        }
        let catalog = self
            .client
            .ordinary_catalog(&FixedCatalogRead { count: 50 })
            .map_err(|error| ReadError::Transport(BoundCatalogError::Transport(error)))?;
        project_catalog(&catalog.rows, &catalog.titles).map_err(|error| match error {
            ReadError::InvalidField(field) => ReadError::InvalidField(field),
            ReadError::Transport(impossible) => match impossible {},
        })
    }
}

/// Actual native SDK list composition through the admitted catalog client.
/// No public read capability or production client binding is added.
pub fn read_bound_catalog<C: ExistingMaxCatalogClient>(
    client: Option<&mut C>,
) -> Result<Vec<Value>, ReadError<BoundCatalogError<C::Error>>> {
    MaxBoundCatalog::from_existing(client)
        .ok_or(ReadError::Transport(BoundCatalogError::Unbound))?
        .list()
}
