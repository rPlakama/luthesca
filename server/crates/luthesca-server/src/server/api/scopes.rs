//! API-key scope catalogue and request-to-scope classification.

use axum::http::Method;
use serde::Serialize;

use crate::server::ApiError;

/// One scope offered by the API key UI and validated on create.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct ScopeDef {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub group: &'static str,
    pub admin_only: bool,
}

/// All supported scopes. Keep this list in sync with [`classify`].
pub const ALL: &[ScopeDef] = &[
    ScopeDef {
        id: "catalog:read",
        label: "Catalog read",
        description: "Libraries, works, series, search and metadata.",
        group: "Catalog",
        admin_only: false,
    },
    ScopeDef {
        id: "media:read",
        label: "Media read",
        description: "Covers, chapters, page images, manifests and raw files.",
        group: "Catalog",
        admin_only: false,
    },
    ScopeDef {
        id: "likes:read",
        label: "Likes read",
        description: "Read liked works and like status.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "likes:write",
        label: "Likes write",
        description: "Like and unlike works.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "progress:read",
        label: "Progress read",
        description: "Read reading progress and sync lists.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "progress:write",
        label: "Progress write",
        description: "Update or clear reading progress.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "bookmarks:read",
        label: "Bookmarks read",
        description: "Read work and reader bookmarks.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "bookmarks:write",
        label: "Bookmarks write",
        description: "Create and delete bookmarks.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "annotations:read",
        label: "Annotations read",
        description: "Read highlights and notes.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "annotations:write",
        label: "Annotations write",
        description: "Create, edit and delete highlights and notes.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "collections:read",
        label: "Collections read",
        description: "Read collections and their items.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "collections:write",
        label: "Collections write",
        description: "Create, edit and delete collections and items.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "history:read",
        label: "History read",
        description: "Read reading history and continue-reading lists.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "history:write",
        label: "History write",
        description: "Delete history entries or clear history.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "prefs:read",
        label: "Preferences read",
        description: "Read account reading and UI preferences.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "prefs:write",
        label: "Preferences write",
        description: "Update account preferences.",
        group: "Reader state",
        admin_only: false,
    },
    ScopeDef {
        id: "ao3:read",
        label: "AO3 read",
        description: "Read cached AO3 data and cached translations.",
        group: "Integrations",
        admin_only: false,
    },
    ScopeDef {
        id: "ao3:write",
        label: "AO3 write",
        description: "Use AO3 session and authoring/translation actions.",
        group: "Integrations",
        admin_only: false,
    },
    ScopeDef {
        id: "admin:read",
        label: "Admin read",
        description: "Read admin diagnostics, accounts, libraries and policies.",
        group: "Administration",
        admin_only: true,
    },
    ScopeDef {
        id: "admin:write",
        label: "Admin write",
        description: "Mutate accounts, libraries, scans, policies and integrations.",
        group: "Administration",
        admin_only: true,
    },
];

/// Whether `scope` is in the catalogue.
#[must_use]
pub fn known(scope: &str) -> bool {
    ALL.iter().any(|definition| definition.id == scope)
}

/// Whether `scope` is restricted to administrator accounts.
#[must_use]
pub fn admin_only(scope: &str) -> bool {
    ALL.iter()
        .find(|definition| definition.id == scope)
        .is_some_and(|definition| definition.admin_only)
}

/// Validates and de-duplicates requested scopes while preserving input order.
///
/// # Errors
///
/// Returns `400` for an empty list or an unknown scope and `403` when a
/// non-administrator asks for an admin scope.
pub fn validate_scopes(requested: &[String], is_admin: bool) -> Result<Vec<String>, ApiError> {
    if requested.is_empty() {
        return Err(ApiError::BadRequest("at least one scope is required"));
    }
    let mut seen = std::collections::HashSet::with_capacity(requested.len());
    let mut scopes = Vec::with_capacity(requested.len());
    for scope in requested {
        let scope = scope.trim();
        if !known(scope) {
            return Err(ApiError::BadRequest("unknown scope"));
        }
        if admin_only(scope) && !is_admin {
            return Err(ApiError::Forbidden);
        }
        if seen.insert(scope.to_owned()) {
            scopes.push(scope.to_owned());
        }
    }
    Ok(scopes)
}

/// What a Bearer API key is allowed to do with a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requirement {
    /// No API key required (health probe).
    Public,
    /// Any valid, active key (client introspection).
    AnyKey,
    /// The key must carry this scope.
    Scope(&'static str),
    /// API keys are not accepted on this route.
    Deny,
}

fn is_read(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

fn read_write(method: &Method, read: &'static str, write: &'static str) -> Requirement {
    Requirement::Scope(if is_read(method) { read } else { write })
}

/// Maps an HTTP method + raw path to the API-key scope it requires.
///
/// Unknown paths are denied so a newly added route cannot accidentally become
/// available to every API key before it is classified here.
#[must_use]
pub fn classify(method: &Method, path: &str) -> Requirement {
    if path == "/health" || path == "/api/v1/health" {
        return Requirement::Public;
    }
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if segments.len() < 3 || segments[0] != "api" || segments[1] != "v1" {
        return Requirement::Deny;
    }
    let rest = &segments[2..];
    match rest[0] {
        "client" if rest == ["client", "me"] => Requirement::AnyKey,
        "api-docs" if rest.len() == 1 => super::docs::classify(method),
        "auth" | "setup" | "api-keys" => Requirement::Deny,
        "libraries" => {
            if is_read(method) {
                Requirement::Scope("catalog:read")
            } else {
                Requirement::Deny
            }
        }
        "search" | "tags" | "fandoms" => {
            if is_read(method) {
                Requirement::Scope("catalog:read")
            } else {
                Requirement::Deny
            }
        }
        "series" => {
            if rest.len() == 3 && rest[2] == "cover" {
                if is_read(method) {
                    Requirement::Scope("media:read")
                } else {
                    Requirement::Deny
                }
            } else if is_read(method) {
                Requirement::Scope("catalog:read")
            } else {
                Requirement::Deny
            }
        }
        "works" => classify_work(method, rest),
        "progress" => read_write(method, "progress:read", "progress:write"),
        "prefs" => read_write(method, "prefs:read", "prefs:write"),
        "bookmarks" => read_write(method, "bookmarks:read", "bookmarks:write"),
        "annotations" => read_write(method, "annotations:read", "annotations:write"),
        "collections" => read_write(method, "collections:read", "collections:write"),
        "history" => read_write(method, "history:read", "history:write"),
        "likes" => read_write(method, "likes:read", "likes:write"),
        "events" => {
            if is_read(method) {
                Requirement::Scope("catalog:read")
            } else {
                Requirement::Deny
            }
        }
        "ao3" => read_write(method, "ao3:read", "ao3:write"),
        "admin" => read_write(method, "admin:read", "admin:write"),
        _ => Requirement::Deny,
    }
}

fn classify_work(method: &Method, rest: &[&str]) -> Requirement {
    if rest.len() < 3 {
        return if is_read(method) {
            Requirement::Scope("catalog:read")
        } else {
            Requirement::Deny
        };
    }
    match rest[2] {
        "cover" | "pages" | "page-manifest" | "neighbors" | "file" | "resources" => {
            if is_read(method) {
                Requirement::Scope("media:read")
            } else {
                Requirement::Deny
            }
        }
        "chapters" => {
            if rest.len() >= 5 && rest[4] == "translate" {
                Requirement::Scope("ao3:write")
            } else if is_read(method) {
                Requirement::Scope("media:read")
            } else {
                Requirement::Deny
            }
        }
        "translate" => Requirement::Scope("ao3:write"),
        "bookmarks" => read_write(method, "bookmarks:read", "bookmarks:write"),
        "annotations" => read_write(method, "annotations:read", "annotations:write"),
        "like" => read_write(method, "likes:read", "likes:write"),
        _ => Requirement::Deny,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_requires_subpath_specific_scopes() {
        assert_eq!(
            classify(&Method::GET, "/api/v1/works"),
            Requirement::Scope("catalog:read")
        );
        assert_eq!(
            classify(&Method::GET, "/api/v1/works/w1/cover"),
            Requirement::Scope("media:read")
        );
        assert_eq!(
            classify(&Method::GET, "/api/v1/works/w1/like"),
            Requirement::Scope("likes:read")
        );
        assert_eq!(
            classify(&Method::PUT, "/api/v1/works/w1/like"),
            Requirement::Scope("likes:write")
        );
        assert_eq!(
            classify(&Method::GET, "/api/v1/works/w1/bookmarks"),
            Requirement::Scope("bookmarks:read")
        );
        assert_eq!(
            classify(&Method::POST, "/api/v1/works/w1/annotations"),
            Requirement::Scope("annotations:write")
        );
        assert_eq!(
            classify(&Method::PUT, "/api/v1/progress/w1"),
            Requirement::Scope("progress:write")
        );
        assert_eq!(
            classify(&Method::GET, "/api/v1/progress/w1"),
            Requirement::Scope("progress:read")
        );
        assert_eq!(
            classify(&Method::GET, "/api/v1/client/me"),
            Requirement::AnyKey
        );
        assert_eq!(classify(&Method::GET, "/api/v1/auth/me"), Requirement::Deny);
        assert_eq!(
            classify(&Method::POST, "/api/v1/api-keys"),
            Requirement::Deny
        );
        assert_eq!(
            classify(&Method::GET, "/api/v1/admin/api/keys"),
            Requirement::Scope("admin:read")
        );
        assert_eq!(
            classify(&Method::PATCH, "/api/v1/admin/api/settings"),
            Requirement::Scope("admin:write")
        );
        assert_eq!(classify(&Method::GET, "/api/v1/unknown"), Requirement::Deny);
    }

    #[test]
    fn scope_validation_rejects_unknown_and_admin_scopes_for_users() {
        let input = vec!["catalog:read".to_owned(), "catalog:read".to_owned()];
        assert_eq!(
            validate_scopes(&input, false).expect("valid"),
            vec!["catalog:read"]
        );
        assert!(validate_scopes(&[], false).is_err());
        assert!(validate_scopes(&["nope".to_owned()], false).is_err());
        assert!(validate_scopes(&["admin:read".to_owned()], false).is_err());
        assert!(validate_scopes(&["admin:read".to_owned()], true).is_ok());
    }
}
