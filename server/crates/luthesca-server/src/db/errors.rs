//! SQLite error classification shared by write handlers.
//!
//! Handlers map a `UNIQUE constraint failed` violation to their route-specific
//! conflict error (`409 username_taken`, `409 library_exists`, `409 conflict`)
//! instead of surfacing a `500`. Keeping the message match in one place means
//! every write path recognises the same SQLite error shape.

/// Whether `error` is a SQLite `UNIQUE constraint failed` violation.
///
/// # Examples
///
/// ```ignore
/// match insert_result {
///     Err(error) if is_unique_violation(&error) => return Err(ApiError::Conflict),
///     Err(error) => return Err(ApiError::database("insert", error)),
///     Ok(_) => {}
/// }
/// ```
#[must_use]
pub fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|database| database.message().contains("UNIQUE constraint failed"))
}
