//! Literary translation subsystem with context-aware sliding window,
//! fiction metadata glossary injection, strict inline HTML tag validation,
//! preset-aware provider tuning, and cancellable per-account job runner.

pub mod audit;
pub mod engine;
pub mod html;
pub mod jobs;
pub mod languages;
pub mod prefs;
pub mod presets;
pub mod prompt;
pub mod work_meta;
