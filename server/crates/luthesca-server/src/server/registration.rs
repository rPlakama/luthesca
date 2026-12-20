//! Config-gated self-service registration: `POST /api/v1/auth/register`.
//!
//! Secure by default: [`crate::config::SecurityConfig::allow_registration`]
//! defaults to `false`, so the only account-management surface remains the
//! administrator console. When an operator opts in, an unauthenticated browser
//! can create a `role = "user"` account under the **same** username,
//! display-name and password policy as `/setup`. The new account receives no
//! `account_library_access` grants: an administrator must still grant library
//! roots before it can read anything.
//!
//! The route is public (there is no session yet), but it rides the T2.2
//! [`super::middleware::guard_mutations`] layer exactly like `/setup`, so a
//! cross-origin `Origin`/`Sec-Fetch-Site` mutation is rejected before this
//! handler runs. Sign-up attempts are rate-limited per client IP through the
//! shared sliding-window limiter under the disjoint `register:ip:{ip}` prefix
//! (threat T8), so creating accounts cannot exhaust the bounded scrypt hasher.
//! Passwords are hashed and never logged, echoed or included in a response.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Extension, Json, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::ao3::FeaturesView;
use super::auth::{
    Account, Role, create_session, needs_setup, now_unix, user_agent, validate_display_name,
    validate_password_policy, validate_username,
};
use super::middleware::{self, ClientIp};
use super::services::Services;
use super::{ApiError, AppState};
use crate::crypto::SecretString;

/// Always role `user`, active, empty prefs: no library grants are inserted.
const INSERT_ACCOUNT: &str = "INSERT INTO accounts \
     (id, username, display_name, password_hash, role, is_active, prefs_json, \
      created_at, updated_at) \
     VALUES (?1, ?2, ?3, ?4, 'user', 1, '{}', ?5, ?6)";

/// The public `/api/v1/auth/register` route, merged by [`super::api_router`].
pub(crate) fn router() -> Router<AppState> {
    Router::new().route("/api/v1/auth/register", post(register))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterRequest {
    username: String,
    display_name: Option<String>,
    password: String,
}

/// Same wire shape as `POST /api/v1/auth/login`: profile plus CSRF token.
#[derive(Debug, Serialize)]
struct RegisterResponse {
    account: Account,
    csrf_token: String,
    features: FeaturesView,
}

/// `POST /api/v1/auth/register`: create one `role = "user"` account and log it
/// in. Disabled unless `security.allow_registration` is true.
async fn register(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(request): Json<RegisterRequest>,
) -> Result<Response, ApiError> {
    if needs_setup(&state).await? {
        return Err(ApiError::SetupRequired);
    }
    if !state.config.security.allow_registration {
        return Err(ApiError::RegistrationDisabled);
    }

    let RegisterRequest {
        username,
        display_name,
        password,
    } = request;
    let username = validate_username(&username)?;
    let display_name = validate_display_name(display_name.as_deref(), &username)?;
    let password = SecretString::new(password);
    validate_password_policy(password.expose())?;

    if let Err(retry_after_secs) = state
        .login_limiter
        .check_and_record(&[format!("register:ip:{ip}")])
    {
        return Err(ApiError::TooManyRequests { retry_after_secs });
    }

    let password_hash = state
        .password_hasher
        .hash_password(password.expose())
        .await
        .map_err(|error| ApiError::crypto("hash registration password", error))?;
    let account = Account {
        id: Uuid::now_v7().to_string(),
        username,
        display_name,
        role: Role::User,
        prefs: serde_json::json!({}),
    };
    let now = super::services::now_ms();
    let inserted = sqlx::query(INSERT_ACCOUNT)
        .bind(&account.id)
        .bind(&account.username)
        .bind(&account.display_name)
        .bind(&password_hash)
        .bind(now)
        .bind(now)
        .execute(&state.databases.library_write)
        .await;
    match inserted {
        Ok(_) => {}
        Err(error) if is_unique_violation(&error) => return Err(ApiError::UsernameTaken),
        Err(error) => return Err(ApiError::database("create registered account", error)),
    }
    // Exactly one epoch bump per successful registration: `create_session`
    // commits its session transaction (bumping the epoch) only after the
    // account INSERT above, so the single bump also announces the new account.
    tracing::info!(account_id = %account.id, "self-service account registered");

    let session = create_session(&state, &account.id, user_agent(&headers)).await?;
    let max_age = u64::try_from(session.expires_at.saturating_sub(now_unix()))
        .unwrap_or(1)
        .max(1);
    let cookie = middleware::session_cookie(&state, &headers, session.token.expose(), max_age)?;
    let features = services.ao3.features().await;
    let body = RegisterResponse {
        account,
        csrf_token: session.csrf_token.expose().to_owned(),
        features,
    };
    let mut response = (StatusCode::CREATED, Json(body)).into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(response)
}

/// SQLite reports the `accounts.username` `UNIQUE COLLATE NOCASE` violation as
/// a database error; map it to the frozen `409 username_taken` contract.
fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|database| database.message().contains("UNIQUE constraint failed"))
}
