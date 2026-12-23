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
pub mod handoff;
pub mod images;
pub mod jar;
pub mod parser;
pub mod service;
pub mod session;
pub mod session_store;
pub mod solver;
pub mod time;
pub mod translate;
pub mod writes;
pub mod writes_author;

pub use config::{
    AdminTranslationDefault, Ao3Config, is_official_ao3_origin, normalize_base_url,
    normalize_optional_mirror_url,
};
pub use crypto::{SecretCipher, SecretString, wipe_string};
pub use db::{Ao3Db, CheckpointMode, KnownTagsDb, default_known_tags_db_path};
pub use diag::{Ao3Diagnostics, HttpDirection, HttpErrorEvent};
pub use error::{Ao3Error, Result};
pub use governor::WriteAction;
pub use handoff::{HandoffRequest, HandoffSource, parse_handoff_payload, parse_handoff_text};
pub use images::CachedImage;
pub use parser::chapters::{
    ChapterEditPrefill, ChapterInput, ManageChapterRow, ManageChaptersPage,
};
pub use parser::comments::{Comment, ParsedComments};
pub use parser::compose::{Choice, WorkDraftInput, WorkEditPrefill, WorkFormOptions};
pub use parser::home::{HomeMessage, HomeModules, HomeNewsPost, HomeReading};
pub use parser::lists::{
    BookmarkEditFields, LiveBookmark, LiveBookmarksPage, LiveFandom, LiveMedium, LiveMediumFandoms,
    LiveReadingItem, LiveReadingsPage, LiveSubscription, LiveSubscriptionsPage, LiveTagHit,
    LiveTagSearchResults,
};
pub use parser::my_works::{MyWorkItem, MyWorksPage};
pub use parser::pseuds::Pseud;
pub use parser::search::{
    LiveSearchQuery, LiveSearchResults, LiveSeries, LiveTagFacets, LiveWork, TagFacet,
};
pub use parser::skins::LiveSkin;
pub use parser::work::{Chapter, WorkPage};
pub use service::{
    Ao3Service, AutocompleteHit, AutocompleteResult, BookmarkCreateRequest, CachedFacets,
    CachedWorkSummary, CachedWorksFilter, CommentEditGuard, ContinueReadingItem, KnownTag,
    KnownTagsImportReport, KnownTagsPage, KnownTagsQuery, LiveListKind, LiveListPayload,
    MirrorHealthStatus, ReadingProgress, RequestLane, TagLookupSource, TagSearchOutcome,
    TagWorksResult, unescape_ao3_tag_param,
};
pub use session::{SessionPingResult, SessionState, SessionStatus, SessionTokenRefreshResult};
pub use session_store::{SessionCookie, SessionStore, StoredSession};
pub use solver::{Solver, SolverDiagnostics, SolverMode, SolverStatus, validate_solver_url};
pub use translate::engine::{TranslationProbe, probe_translation_engine};
pub use translate::jobs::{
    TranslateScope, TranslationJobState, TranslationProgress, WorkTranslation,
};
pub use translate::prefs::{TranslationPrefsUpdate, TranslationPrefsView};
pub use writes::{AuditEntry, CommentOutcome, KudosOutcome, SubscribeOutcome};
pub use writes_author::{ChapterSave, PostMode, PostedWork, SavedChapter};
