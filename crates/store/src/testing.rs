//! For tests only: a fresh, empty database for each call.
//!
//! Set `CF_TEST_POSTGRES` to a Postgres server URL (e.g. `postgres://postgres@127.0.0.1:5432/postgres`) and every
//! call creates a new database there; otherwise the database is a SQLite file in `dir`. CI runs the tests both ways.

use crate::Result;
use std::path::Path;

/// Postgres server URL from `CF_TEST_POSTGRES`, if the tests should run on Postgres.
pub fn postgres_server() -> Option<String> {
    std::env::var("CF_TEST_POSTGRES").ok().filter(|u| !u.trim().is_empty())
}

/// URL of a new, empty database named after `name` (a SQLite file in `dir`, or a new Postgres database).
pub async fn database_url(dir: &Path, name: &str) -> Result<String> {
    let Some(server) = postgres_server() else {
        return Ok(format!("sqlite://{}/{name}.db", dir.display()));
    };
    let db_name =
        format!("cft_{}_{}", name.chars().filter(char::is_ascii_alphanumeric).collect::<String>(), clinicflow_domain::new_id().replace('-', "")).to_lowercase();
    crate::tenants::create_postgres_database(&server, &db_name).await
}
