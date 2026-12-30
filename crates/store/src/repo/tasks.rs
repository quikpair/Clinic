//! Staff tasks (mock-up docs/mockups/tasks-kiosk-portal-operations.html): for one person, or for everyone with a role at
//! the clinic. The first to press Done closes it.

use super::lab::{V, insert};
use super::notifications::{self, New, To};
use super::patients::shown_name;
use crate::{Db, Result, StoreError, now_ms, today};
use clinicflow_domain::new_id;
use clinicflow_domain::roles::Role;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// "Nurses", not "Nurse": a task for a role is for all of them.
fn team(role: &str) -> String {
    match Role::parse(role) {
        Some(Role::Nurse) => "Nurses".into(),
        Some(Role::Doctor) => "Doctors".into(),
        Some(r) => r.label().into(),
        None => role.into(),
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub patient_id: Option<String>,
    pub patient_name: Option<String>,
    pub owner_user_id: Option<String>,
    pub owner_name: Option<String>,
    #[serde(skip)]
    pub owner_role: Option<String>,
    /// Who it is for, when it is for a role.
    #[sqlx(skip)]
    pub team: Option<String>,
    pub due_on: Option<String>,
    pub created_by: String,
    pub from_name: Option<String>,
    pub created_at: i64,
    pub done_by: Option<String>,
    pub completed_at: Option<i64>,
}

const ROW: &str = "SELECT t.id, t.title, t.patient_id, p.full_name AS patient_name, t.owner_user_id, o.name AS owner_name, t.owner_role, t.due_on, t.created_by, \
    c.name AS from_name, t.created_at, d.name AS done_by, t.completed_at FROM tasks t LEFT JOIN patients p ON p.id = t.patient_id \
    LEFT JOIN users o ON o.id = t.owner_user_id LEFT JOIN users c ON c.id = t.created_by LEFT JOIN users d ON d.id = t.completed_by WHERE t.deleted_at IS NULL";

/// Mine: given to me, or to a role I hold at that clinic. Binds my id twice.
const MINE: &str = "(t.owner_user_id = ? OR EXISTS (SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = ? AND r.key = t.owner_role \
    AND (ur.clinic_id IS NULL OR ur.clinic_id = t.clinic_id) AND ur.deleted_at IS NULL))";

/// `which`: mine | given | done (the last 100, mine or given by me). Without `patients`, whom a task is about stays hidden.
pub async fn list(db: &Db, user: &str, which: &str, patients: bool) -> Result<Vec<Task>> {
    let sql = match which {
        "given" => format!("{ROW} AND t.status = 'requested' AND t.created_by = ? ORDER BY COALESCE(t.due_on, '9999'), t.created_at"),
        "done" => format!("{ROW} AND t.status = 'completed' AND ({MINE} OR t.created_by = ?) ORDER BY t.completed_at DESC LIMIT 100"),
        _ => format!("{ROW} AND t.status = 'requested' AND {MINE} ORDER BY COALESCE(t.due_on, '9999'), t.created_at"),
    };
    let q = db.sql(&sql);
    let mut query = sqlx::query_as::<_, Task>(&q);
    for _ in 0..sql.matches('?').count() {
        query = query.bind(user);
    }
    let rows = query.fetch_all(db.pool()).await?;
    Ok(rows
        .into_iter()
        .map(|mut t| {
            t.team = t.owner_role.as_deref().map(team);
            t.patient_name = t.patient_name.filter(|_| patients).map(|n| shown_name(&n));
            t.patient_id = t.patient_id.filter(|_| patients);
            t
        })
        .collect())
}

/// How many of my tasks are due today or late: the number in the menu.
pub async fn due(db: &Db, user: &str) -> Result<i64> {
    let q = db.sql(&format!("SELECT CAST(COUNT(*) AS BIGINT) FROM tasks t WHERE t.deleted_at IS NULL AND t.status = 'requested' AND t.due_on <= ? AND {MINE}"));
    Ok(sqlx::query_scalar(&q).bind(today()).bind(user).bind(user).fetch_one(db.pool()).await?)
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Options {
    /// Roles someone holds at this clinic.
    pub teams: Vec<Choice>,
    pub people: Vec<Choice>,
}

/// Who can be given a task at this clinic.
pub async fn options(db: &Db, clinic_id: &str) -> Result<Options> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(&db.sql(
        "SELECT u.id, u.name, r.key FROM users u JOIN user_roles ur ON ur.user_id = u.id JOIN roles r ON r.id = ur.role_id \
         WHERE u.status = 'active' AND u.can_sign_in = 1 AND u.deleted_at IS NULL AND ur.deleted_at IS NULL AND (ur.clinic_id IS NULL OR ur.clinic_id = ?) ORDER BY u.name, u.id",
    ))
    .bind(clinic_id)
    .fetch_all(db.pool())
    .await?;
    let mut people: Vec<Choice> = vec![];
    for (id, name, _) in &rows {
        if !people.iter().any(|p| p.id == *id) {
            people.push(Choice { id: id.clone(), name: name.clone() });
        }
    }
    let teams =
        Role::ALL.into_iter().filter(|r| rows.iter().any(|x| x.2 == r.as_str())).map(|r| Choice { id: r.as_str().into(), name: team(r.as_str()) }).collect();
    Ok(Options { teams, people })
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct NewTask {
    pub title: String,
    pub patient_id: Option<String>,
    pub user_id: Option<String>,
    pub role: Option<String>,
    pub due_on: Option<String>,
}

pub async fn add(db: &Db, clinic_id: &str, t: &NewTask, by: &str) -> Result<String> {
    let title = t.title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(StoreError::Invalid("Write what needs doing, in up to 200 letters".into()));
    }
    let some = |v: &Option<String>| v.clone().filter(|s| !s.trim().is_empty());
    let (user, role, due, patient) = (some(&t.user_id), some(&t.role), some(&t.due_on), some(&t.patient_id));
    let who = options(db, clinic_id).await?;
    let known = match (&user, &role) {
        (Some(u), None) => who.people.iter().any(|p| p.id == *u),
        (None, Some(r)) => who.teams.iter().any(|p| p.id == *r),
        _ => false,
    };
    if !known {
        return Err(StoreError::Invalid("Choose who does it".into()));
    }
    if let Some(d) = &due {
        if clinicflow_domain::booking::add_days(d, 0).as_deref() != Some(d) {
            return Err(StoreError::Invalid("Pick a day".into()));
        }
        if d.as_str() < today().as_str() {
            return Err(StoreError::Invalid("Pick today or a later day".into()));
        }
    }
    if let Some(p) = &patient {
        super::patients::get(db, p).await?;
    }
    let id = new_id();
    let mut tx = db.begin().await?;
    insert(
        &mut tx,
        "tasks",
        &id,
        &[
            ("clinic_id", V::T(Some(clinic_id))),
            ("title", V::T(Some(title))),
            ("patient_id", V::T(patient.as_deref())),
            ("owner_user_id", V::T(user.as_deref())),
            ("owner_role", V::T(role.as_deref())),
            ("due_on", V::T(due.as_deref())),
            ("status", V::T(Some("requested"))),
            ("created_by", V::T(Some(by))),
            ("created_at", V::N(Some(now_ms()))),
        ],
    )
    .await?;
    if let Some(u) = user.as_deref().filter(|u| *u != by) {
        let n = New {
            to: To::User(u),
            clinic_id: Some(clinic_id),
            kind: "task.new",
            title: "New task".into(),
            body: title.into(),
            action_url: None,
            urgent: false,
        };
        notifications::notify(&mut tx, n).await?;
    }
    if let Some(r) = role.as_deref().and_then(Role::parse) {
        notifications::notify_clinic(&mut tx, &[r], clinic_id, Some(by), "task.new", "New task", title, "/tasks").await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// Close a task: whoever it is for, or who gave it. Only the first press counts.
pub async fn done(db: &Db, id: &str, user: &str) -> Result<()> {
    let q = db.sql(&format!("SELECT t.status, d.name FROM tasks t LEFT JOIN users d ON d.id = t.completed_by WHERE t.id = ? AND t.deleted_at IS NULL AND ({MINE} OR t.created_by = ?)"));
    let found: Option<(String, Option<String>)> = sqlx::query_as(&q).bind(id).bind(user).bind(user).bind(user).fetch_optional(db.pool()).await?;
    let (_, by) = found.ok_or(StoreError::NotFound)?;
    let mut tx = db.begin().await?;
    let q = tx.sql(
        "UPDATE tasks SET status = 'completed', completed_by = ?, completed_at = ?, version = version + 1, updated_at = ?, updated_by_device = ? \
         WHERE id = ? AND status = 'requested'",
    );
    let (hlc, dev) = (tx.hlc(), tx.device());
    let n = sqlx::query(&q).bind(user).bind(now_ms()).bind(hlc).bind(dev).bind(id).execute(&mut *tx.tx).await?.rows_affected();
    if n == 0 {
        return Err(StoreError::Conflict(format!("{} already did this", by.unwrap_or_else(|| "Someone".into()))));
    }
    tx.log("tasks", id, "update", &json!({"status": "completed", "completed_by": user})).await?;
    tx.commit().await
}
