//! ClinicFlow storage. One code path for Postgres (cloud) and SQLite (clinic hub and devices):
//! portable SQL with `?` placeholders (rewritten to `$1…` for Postgres), TEXT ids, BIGINT numbers.
//! Every write to a synced table goes through [`Tx`], which stamps version / HLC / device and appends to the
//! change log in the same transaction (doc 03).

pub mod addons;
pub mod backup;
mod db;
pub mod help;
pub mod licence;
pub mod live;
mod migrate;
pub mod outbox;
pub mod plans;
pub mod platform;
pub mod repo;
pub mod seal;
pub mod storage;
pub mod sync;
pub mod tenants;
pub mod testing;

pub use db::{Backend, Db, Tx, day_ms, day_of, local_stamp, now_ms, today, valid_schema};
pub use seal::Sealer;
pub use tenants::{Places, Tenant, Tenants};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database: {0}")]
    Db(#[from] sqlx::Error),
    #[error("not found")]
    NotFound,
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Invalid(String),
    #[error("secret: {0}")]
    Seal(String),
    /// The other side of a sync could not be reached or refused (shown to staff as is).
    #[error("{0}")]
    Remote(String),
}

impl StoreError {
    /// A unique index refused the row (the same thing arrived twice).
    pub fn is_unique_violation(&self) -> bool {
        match self {
            StoreError::Db(sqlx::Error::Database(e)) => e.is_unique_violation(),
            _ => false,
        }
    }
}

pub type Result<T, E = StoreError> = std::result::Result<T, E>;
