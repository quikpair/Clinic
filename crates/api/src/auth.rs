use crate::{ApiError, AppState};
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use clinicflow_domain::roles::Permission;
use clinicflow_store::repo::auth::{self, User};
use clinicflow_store::{Db, Tenant};

/// The signed-in staff member. Token: `Authorization: Bearer <tenant-slug>.<secret>`.
pub struct Auth {
    pub tenant: Tenant,
    pub db: Db,
    pub user: User,
    pub token: String,
}

impl Auth {
    pub fn require(&self, p: Permission) -> Result<(), ApiError> {
        if self.user.may(p) { Ok(()) } else { Err(ApiError::forbidden("You do not have access to this")) }
    }
    pub fn module(&self, m: &str) -> Result<(), ApiError> {
        if self.tenant.has_module(m) { Ok(()) } else { Err(ApiError::forbidden(format!("{m} is not in this clinic's plan"))) }
    }
    /// Any of the user's roles allows it (no error).
    pub fn can(&self, p: Permission) -> bool {
        self.user.may(p)
    }
    pub fn is_admin(&self) -> bool {
        self.user.is_admin()
    }
}

/// An AI assistant's call to one of our own routes (`crate::assistant`). Only this server can attach it to a request.
#[derive(Clone)]
pub(crate) struct Assistant {
    pub tenant: Tenant,
    pub db: Db,
    pub user: User,
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        if let Some(a) = parts.extensions.get::<Assistant>().cloned() {
            return Ok(Auth { tenant: a.tenant, db: a.db, user: a.user, token: String::new() });
        }
        let header = parts.headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let bearer = header.strip_prefix("Bearer ").ok_or_else(ApiError::unauthorized)?;
        let (slug, token) = bearer.split_once('.').ok_or_else(ApiError::unauthorized)?;
        let tenant = state.tenants.by_slug(slug).await.map_err(|_| ApiError::unauthorized())?;
        tracing::Span::current().record("company", tenant.slug.as_str());
        open_for_staff(&tenant)?;
        let db = state.tenants.db(&tenant).await?;
        let user = auth::user_by_token(&db, token).await.map_err(|_| ApiError::unauthorized())?;
        if state.first_run_setup && parts.method != axum::http::Method::GET {
            // A PC long without ClinicFlow online shows everything and changes nothing, but can always sync.
            let path = parts.uri.path();
            let free = ["/sync/", "/auth/", "/this-pc"].iter().any(|p| path.strip_prefix("/api").unwrap_or(path).starts_with(p));
            if !free && clinicflow_store::licence::ended(&db, &tenant.slug).await? {
                return Err(ApiError::forbidden(clinicflow_store::licence::ENDED));
            }
        }
        let actor = match &user.helper {
            Some(h) => clinicflow_store::help::acting(h),
            None => user.id.clone(),
        };
        if user.helper.is_some() && parts.method != axum::http::Method::GET {
            let path = parts.uri.path();
            // Leaving is always allowed; the person's own password and second step never are the helper's.
            if user.read_only && !path.ends_with("/auth/logout") {
                return Err(ApiError::forbidden("You are only looking. Open the company again with changes allowed."));
            }
            if path.contains("/me/") {
                return Err(ApiError::forbidden("Only the person can change their own account"));
            }
        }
        Ok(Auth { tenant, db: db.acting(&actor), user, token: token.to_owned() })
    }
}

/// Staff may use a company only while it is active (not paused, being set up or being moved).
pub(crate) fn open_for_staff(tenant: &Tenant) -> Result<(), ApiError> {
    let wait = |code, msg: &str| Err(ApiError::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, code, msg));
    match tenant.status.as_str() {
        "active" => Ok(()),
        "moving" => wait("moving", "Your clinic's data is being moved. Try again in a minute."),
        "setting_up" => wait("setting_up", "This clinic is still being set up. Try again in a minute."),
        _ => Err(ApiError::forbidden("This clinic's account is paused")),
    }
}
