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
        if clinicflow_domain::roles::any_can(&self.user.role_list(), p) { Ok(()) } else { Err(ApiError::forbidden("You do not have access to this")) }
    }
    pub fn module(&self, m: &str) -> Result<(), ApiError> {
        if self.tenant.has_module(m) { Ok(()) } else { Err(ApiError::forbidden(format!("{m} is not in this clinic's plan"))) }
    }
    /// Any of the user's roles allows it (no error).
    pub fn can(&self, p: Permission) -> bool {
        clinicflow_domain::roles::any_can(&self.user.role_list(), p)
    }
    pub fn is_admin(&self) -> bool {
        self.user.is_admin()
    }
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let header = parts.headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let bearer = header.strip_prefix("Bearer ").ok_or_else(ApiError::unauthorized)?;
        let (slug, token) = bearer.split_once('.').ok_or_else(ApiError::unauthorized)?;
        let tenant = state.tenants.by_slug(slug).await.map_err(|_| ApiError::unauthorized())?;
        open_for_staff(&tenant)?;
        let db = state.tenants.db(&tenant).await?;
        let user = auth::user_by_token(&db, token).await.map_err(|_| ApiError::unauthorized())?;
        Ok(Auth { tenant, db, user, token: token.to_owned() })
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
