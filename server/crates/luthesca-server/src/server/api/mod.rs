//! API-key authentication, scopes, policy and management endpoints.

mod admin;
#[cfg(test)]
#[path = "auth_flow_tests.rs"]
mod auth_flow_tests;
pub mod docs;
mod keys;
#[cfg(test)]
#[path = "progress_pdf_tests.rs"]
mod progress_pdf_tests;
pub mod runtime;
pub mod scopes;
#[cfg(test)]
#[path = "security_tests.rs"]
mod security_tests;

use axum::Router;

use crate::server::AppState;

/// The API-key management, client introspection, docs and admin API routes.
pub fn router() -> Router<AppState> {
    keys::router().merge(admin::router()).merge(docs::router())
}
