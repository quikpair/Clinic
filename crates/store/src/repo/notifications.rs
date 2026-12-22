//! In-app notifications (doc 15): to one person, or to everyone in a role.

use crate::{Db, Result, Tx, now_ms};
use serde::Serialize;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Notification {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub link: Option<String>,
    pub urgent: i64,
    pub created_at: i64,
    pub read_at: Option<i64>,
}

pub struct New<'a> {
    pub user_id: Option<&'a str>,
    pub role: Option<&'a str>,
    pub kind: &'a str,
    pub title: String,
    pub body: String,
    pub link: Option<String>,
    pub urgent: bool,
}

pub async fn notify(tx: &mut Tx, n: New<'_>) -> Result<()> {
    let q = tx.sql("INSERT INTO notifications (id, user_id, role, kind, title, body, link, urgent, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)");
    sqlx::query(&q)
        .bind(clinicflow_domain::new_id())
        .bind(n.user_id)
        .bind(n.role)
        .bind(n.kind)
        .bind(n.title)
        .bind(n.body)
        .bind(n.link)
        .bind(super::flag(n.urgent))
        .bind(now_ms())
        .execute(&mut *tx.tx)
        .await?;
    Ok(())
}

pub async fn for_user(db: &Db, user_id: &str, role: &str, limit: i64) -> Result<Vec<Notification>> {
    Ok(sqlx::query_as(&db.sql("SELECT id, kind, title, body, link, urgent, created_at, read_at FROM notifications WHERE user_id = ? OR (user_id IS NULL AND role = ?) ORDER BY created_at DESC LIMIT ?"))
        .bind(user_id)
        .bind(role)
        .bind(limit)
        .fetch_all(db.pool())
        .await?)
}

pub async fn mark_read(db: &Db, id: &str) -> Result<()> {
    sqlx::query(&db.sql("UPDATE notifications SET read_at = ? WHERE id = ? AND read_at IS NULL")).bind(now_ms()).bind(id).execute(db.pool()).await?;
    Ok(())
}
