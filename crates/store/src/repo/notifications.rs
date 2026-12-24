//! In-app staff notifications (today's `app_notifications`, doc 15): to one person, or to everyone holding a role
//! (one row each, so each person reads their own).

use crate::{Db, Result, Tx, now_ms};
use clinicflow_domain::roles::Role;
use serde::Serialize;
use serde_json::json;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Notification {
    pub id: String,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    pub kind: String,
    pub priority: String,
    pub title: String,
    pub body: Option<String>,
    pub action_url: Option<String>,
    pub created_at: i64,
    pub read_at: Option<i64>,
}

pub enum To<'a> {
    User(&'a str),
    Role(Role),
}

pub struct New<'a> {
    pub to: To<'a>,
    pub clinic_id: Option<&'a str>,
    /// Event key, e.g. `billing.ready`.
    pub kind: &'a str,
    pub title: String,
    pub body: String,
    pub action_url: Option<String>,
    pub urgent: bool,
}

pub async fn notify(tx: &mut Tx, n: New<'_>) -> Result<()> {
    let users = match n.to {
        To::User(u) => vec![u.to_owned()],
        To::Role(r) => super::auth::users_with_role(tx, r).await?,
    };
    for user in users {
        let (id, now) = (clinicflow_domain::new_id(), now_ms());
        let q = tx.sql(
            "INSERT INTO app_notifications (id, clinic_id, user_id, type, priority, title, body, action_url, created_at, version, updated_at, updated_by_device) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
        );
        let (hlc, dev) = (tx.hlc(), tx.device());
        sqlx::query(&q)
            .bind(&id)
            .bind(n.clinic_id)
            .bind(&user)
            .bind(n.kind)
            .bind(if n.urgent { "high" } else { "normal" })
            .bind(&n.title)
            .bind(&n.body)
            .bind(&n.action_url)
            .bind(now)
            .bind(hlc)
            .bind(dev)
            .execute(&mut *tx.tx)
            .await?;
        tx.log("app_notifications", &id, "insert", &json!({"user_id": user, "type": n.kind})).await?;
        super::staff_push::later(tx, &id, &user, n.kind, n.urgent, now).await?;
    }
    Ok(())
}

/// Tell everyone holding one of these roles at this clinic (or at every clinic), each once, leaving out `except`
/// (who did it). Returns nothing: having nobody to tell is fine.
#[allow(clippy::too_many_arguments)]
pub async fn notify_clinic(tx: &mut Tx, roles: &[Role], clinic_id: &str, except: Option<&str>, kind: &str, title: &str, body: &str, url: &str) -> Result<()> {
    let mut users = std::collections::BTreeSet::new();
    for r in roles {
        let at: Vec<String> = sqlx::query_scalar(&tx.sql(
            "SELECT DISTINCT u.id FROM users u JOIN user_roles ur ON ur.user_id = u.id JOIN roles r ON r.id = ur.role_id \
             WHERE r.key = ? AND (ur.clinic_id = ? OR ur.clinic_id IS NULL) AND u.status = 'active' AND u.deleted_at IS NULL AND ur.deleted_at IS NULL",
        ))
        .bind(r.as_str())
        .bind(clinic_id)
        .fetch_all(&mut *tx.tx)
        .await?;
        users.extend(at);
    }
    for u in users.iter().filter(|u| Some(u.as_str()) != except) {
        let n = New { to: To::User(u), clinic_id: Some(clinic_id), kind, title: title.into(), body: body.into(), action_url: Some(url.into()), urgent: false };
        notify(tx, n).await?;
    }
    Ok(())
}

pub async fn for_user(db: &Db, user_id: &str, limit: i64) -> Result<Vec<Notification>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT id, type, priority, title, body, action_url, created_at, read_at FROM app_notifications WHERE user_id = ? AND deleted_at IS NULL ORDER BY created_at DESC LIMIT ?",
    ))
    .bind(user_id)
    .bind(limit)
    .fetch_all(db.pool())
    .await?)
}

/// Mark one of the user's notifications read.
pub async fn mark_read(db: &Db, user_id: &str, id: &str) -> Result<()> {
    sqlx::query(&db.sql("UPDATE app_notifications SET read_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? WHERE id = ? AND user_id = ? AND read_at IS NULL"))
        .bind(now_ms())
        .bind(db.hlc())
        .bind(db.device_id())
        .bind(id)
        .bind(user_id)
        .execute(db.pool())
        .await?;
    Ok(())
}
