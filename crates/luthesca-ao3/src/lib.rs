//! `luthesca-ao3`: Multi-account AO3 client, SQLite cache, FTS5 search,
//! SSRF-guarded image cache, reader write actions, and literary translation engine.

pub mod client;
pub mod config;
pub mod consts;
pub mod cookie_file;
pub mod crypto;
pub mod db;
pub mod diag;
pub mod error;
pub mod governor;
pub mod images;
pub mod jar;
pub mod parser;
pub mod service;
pub mod session;
pub mod time;
pub mod translate;
pub mod writes;

pub use config::{AdminTranslationDefault, Ao3Config};
pub use crypto::{SecretCipher, SecretString, wipe_string};
pub use db::{Ao3Db, CheckpointMode};
pub use diag::{HttpDirection, HttpErrorEvent};
pub use error::{Ao3Error, Result};
pub use images::CachedImage;
pub use parser::comments::{Comment, ParsedComments};
pub use parser::lists::{
    BookmarkEditFields, LiveBookmark, LiveBookmarksPage, LiveFandom, LiveMedium, LiveMediumFandoms,
    LiveReadingItem, LiveReadingsPage, LiveSubscription, LiveSubscriptionsPage, LiveTagHit,
    LiveTagSearchResults,
};
pub use parser::pseuds::Pseud;
pub use parser::search::{
    LiveSearchQuery, LiveSearchResults, LiveSeries, LiveTagFacets, LiveWork, TagFacet,
};
pub use parser::work::{Chapter, WorkPage};
pub use service::{
    Ao3Service, AutocompleteHit, BookmarkCreateRequest, CachedWorkSummary, CommentEditGuard,
    ContinueReadingItem, LiveListKind, LiveListPayload, ReadingProgress,
};
pub use session::{SessionState, SessionStatus};
pub use translate::jobs::{TranslationJobState, TranslationProgress};
pub use translate::prefs::{TranslationPrefsUpdate, TranslationPrefsView};
pub use writes::{AuditEntry, CommentOutcome, KudosOutcome, SubscribeOutcome};
