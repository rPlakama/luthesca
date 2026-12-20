//! Search engine selection, query sanitization and budget arithmetic.
//!
//! The FTS5 tokenizer here is the single sanitizer for both engines: it mirrors
//! `references/musika/src/search.rs`, turning every whitespace token into a
//! double-quoted prefix (`"re"*`) so FTS5 operators typed by a user stay
//! literal.

/// `search.nucleo_budget_mib` default from the reference configuration.
pub const DEFAULT_NUCLEO_BUDGET_MIB: u64 = 64;

/// Largest page/result window any caller may request; keeps one query bounded.
pub const MAX_SEARCH_LIMIT: i64 = 500;

/// Keyset page size for FTS rebuilds and catalog exports. `OFFSET` is never
/// used, so page `N` costs the same as page 1 even on a 100k-work catalog.
pub const KEY_PAGE: i64 = 500;

/// The active search engine (`search.engine` in the reference configuration).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Engine {
    /// Nucleo answers first; FTS5 answers/backfills whatever it left short.
    #[default]
    Hybrid,
    /// The in-process fuzzy catalog only.
    Nucleo,
    /// SQLite FTS5 only.
    Fts,
}

impl Engine {
    /// Parses the `?engine=` / config value, defaulting to [`Engine::Hybrid`].
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "nucleo" => Self::Nucleo,
            "fts" => Self::Fts,
            _ => Self::Hybrid,
        }
    }

    /// The wire/config spelling of this engine.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hybrid => "hybrid",
            Self::Nucleo => "nucleo",
            Self::Fts => "fts",
        }
    }

    pub(crate) fn uses_nucleo(self) -> bool {
        !matches!(self, Self::Fts)
    }

    pub(crate) fn uses_fts(self) -> bool {
        !matches!(self, Self::Nucleo)
    }
}

/// Strips punctuation so `(hello`, `"kid a"` and `[1979]` narrow to the same
/// words as their bare text: letters/digits (Unicode-aware) and whitespace
/// survive, every other character becomes a separator, and whitespace collapses.
///
/// This is the single sanitizer for both engines, so the fuzzy catalog and the
/// FTS5 query always agree on what a user "typed".
pub fn clean_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut need_space = false;
    for ch in raw.chars() {
        if ch.is_alphanumeric() {
            if need_space && !out.is_empty() {
                out.push(' ');
            }
            out.push(ch);
            need_space = false;
        } else {
            need_space = true;
        }
    }
    out
}

/// Turns raw user input into a safe FTS5 prefix query.
///
/// Every token is double-quoted (`"` doubled per FTS5's quoted-string escape)
/// and suffixed with `*`, so `NEAR(`, `OR`, `-` and `*` are literal text and
/// `"re"` matches `"Re:Zero"` while the user is still typing. Returns an empty
/// string when nothing survives [`clean_query`], in which case the caller must
/// not touch SQLite at all.
pub fn fts_query(raw: &str) -> String {
    clean_query(raw)
        .split_whitespace()
        .map(|token| format!("\"{}\"*", token.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Converts a `search.nucleo_budget_mib` config value into bytes.
pub fn budget_bytes(mib: u64) -> usize {
    usize::try_from(mib)
        .unwrap_or(usize::MAX)
        .saturating_mul(1024 * 1024)
}
