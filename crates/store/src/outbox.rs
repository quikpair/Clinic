//! Outbox: side effects (WhatsApp sends, coexistence sync) recorded in the same transaction as the change that
//! causes them, and carried out by a worker with retries.

use crate::{Db, Result, Tx, now_ms};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Job {
    pub id: String,
    pub kind: String,
    pub dedupe_key: String,
    pub payload: String,
    pub attempts: i64,
}

impl Job {
    pub fn payload(&self) -> Value {
        serde_json::from_str(&self.payload).unwrap_or(Value::Null)
    }
}

pub const MAX_ATTEMPTS: i64 = 8;

/// Record a job. The same `dedupe_key` twice is recorded once.
pub async fn enqueue(tx: &mut Tx, kind: &str, dedupe_key: &str, payload: &Value) -> Result<()> {
    let q = tx.sql("INSERT INTO outbox (id, kind, dedupe_key, payload, status, attempts, run_at, created_at) VALUES (?, ?, ?, ?, 'pending', 0, ?, ?) ON CONFLICT (dedupe_key) DO NOTHING");
    let now = now_ms();
    sqlx::query(&q).bind(clinicflow_domain::new_id()).bind(kind).bind(dedupe_key).bind(payload.to_string()).bind(now).bind(now).execute(&mut *tx.tx).await?;
    Ok(())
}

/// Take up to `limit` due jobs. Each job is claimed by one worker only (conditional update).
pub async fn claim(db: &Db, limit: i64) -> Result<Vec<Job>> {
    let now = now_ms();
    let rows: Vec<Job> = sqlx::query_as(
        &db.sql("SELECT id, kind, dedupe_key, payload, attempts FROM outbox WHERE status IN ('pending', 'retry') AND run_at <= ? ORDER BY run_at LIMIT ?"),
    )
    .bind(now)
    .bind(limit)
    .fetch_all(db.pool())
    .await?;
    let mut out = Vec::new();
    for j in rows {
        let r = sqlx::query(&db.sql("UPDATE outbox SET status = 'running', attempts = attempts + 1 WHERE id = ? AND status IN ('pending', 'retry')"))
            .bind(&j.id)
            .execute(db.pool())
            .await?;
        if r.rows_affected() == 1 {
            out.push(Job { attempts: j.attempts + 1, ..j });
        }
    }
    Ok(out)
}

/// What has not gone out yet: (kind, how many, the oldest).
pub async fn waiting(db: &Db) -> Result<Vec<(String, i64, i64)>> {
    let q = "SELECT kind, CAST(COUNT(*) AS BIGINT), MIN(created_at) FROM outbox WHERE status IN ('pending', 'retry') GROUP BY kind";
    Ok(sqlx::query_as(q).fetch_all(db.pool()).await?)
}

/// When a file was last kept for this company.
pub async fn last_file(db: &Db) -> Result<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT MAX(created_at) FROM documents").fetch_one(db.pool()).await?)
}

pub async fn done(db: &Db, id: &str) -> Result<()> {
    sqlx::query(&db.sql("UPDATE outbox SET status = 'done', done_at = ?, last_error = NULL WHERE id = ?")).bind(now_ms()).bind(id).execute(db.pool()).await?;
    Ok(())
}

/// Retry later with back-off (30 s, 1 min, 2 min … up to 1 h), or give up when `permanent` or out of attempts.
pub async fn fail(db: &Db, job: &Job, error: &str, permanent: bool) -> Result<()> {
    let give_up = permanent || job.attempts >= MAX_ATTEMPTS;
    let delay = (30_000i64 << (job.attempts.clamp(1, 8) - 1)).min(3_600_000);
    let err: String = error.chars().take(500).collect();
    sqlx::query(&db.sql("UPDATE outbox SET status = ?, run_at = ?, last_error = ? WHERE id = ?"))
        .bind(if give_up { "failed" } else { "retry" })
        .bind(now_ms() + delay)
        .bind(err)
        .bind(&job.id)
        .execute(db.pool())
        .await?;
    Ok(())
}

/// Put a claimed job back until `run_at` (quiet hours); it does not count as a try.
pub async fn later(db: &Db, job: &Job, run_at: i64) -> Result<()> {
    sqlx::query(&db.sql("UPDATE outbox SET status = 'pending', attempts = ?, run_at = ? WHERE id = ?"))
        .bind(job.attempts - 1)
        .bind(run_at)
        .bind(&job.id)
        .execute(db.pool())
        .await?;
    Ok(())
}

/// Jobs left `running` by a crashed worker go back to the queue.
pub async fn recover_stuck(db: &Db, older_than_ms: i64) -> Result<u64> {
    let r = sqlx::query(&db.sql("UPDATE outbox SET status = 'retry' WHERE status = 'running' AND run_at < ?"))
        .bind(now_ms() - older_than_ms)
        .execute(db.pool())
        .await?;
    Ok(r.rows_affected())
}
