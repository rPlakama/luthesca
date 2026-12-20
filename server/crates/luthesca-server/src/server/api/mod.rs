//! API-key authentication, scopes, policy and management endpoints.

mod admin;
pub mod docs;
mod keys;
pub mod runtime;
pub mod scopes;

use axum::Router;

use crate::server::AppState;

/// The API-key management, client introspection, docs and admin API routes.
pub fn router() -> Router<AppState> {
    keys::router().merge(admin::router()).merge(docs::router())
}
