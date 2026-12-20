//! Tests for `fd` discovery, root guards, stat gate and archive classifier.
//!
//! Moved out of `scanner/mod.rs` to keep every file below the <800 LOC ceiling.

use super::{
    ArchiveClassification, EmptyRootGuard, FdScanner, FileFingerprint, RootBaseline, RootVerdict,
    ScanOptions, StatGate, classify_archive, ensure_within_root, stream_nul_paths, validate_roots,
};
use crate::scanner::{ScanError, ScanProgress, ScanStage, ScanWarning, ScanWarningCode};

use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Fail fast instead of hanging if `fd` is not on `PATH` (outside the Nix devShell).
fn fd_available() -> bool {
    std::process::Command::new("fd")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let file = std::fs::File::create(path).expect("create synthetic zip");
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in entries {
        writer.start_file(*name, options).expect("start zip entry");
        std::io::Write::write_all(&mut writer, bytes).expect("write zip entry");
    }
    writer.finish().expect("finish zip");
}

#[test]
fn empty_root_abort_guard_protects_only_populated_roots() {
    let root = PathBuf::from("/library/manga");
    let guard = EmptyRootGuard::new(
        true,
        [RootBaseline {
            root: root.clone(),
            existing_works: 42,
        }],
    );
    assert_eq!(
        guard.verdict(&root, 0),
        RootVerdict::EmptyButCatalogued { existing_works: 42 }
    );
    assert_eq!(guard.verdict(&root, 1), RootVerdict::Healthy);
    assert_eq!(
        guard.verdict(Path::new("/library/new"), 0),
        RootVerdict::Healthy
    );
    let disabled = EmptyRootGuard::new(
        false,
        [RootBaseline {
            root: root.clone(),
            existing_works: 42,
        }],
    );
    assert_eq!(disabled.verdict(&root, 0), RootVerdict::Healthy);
}

#[test]
fn symlink_escape_is_rejected_but_contained_paths_pass() {
    let root = tempfile::tempdir().expect("root tempdir");
    let outside = tempfile::tempdir().expect("outside tempdir");
    let canonical_root = std::fs::canonicalize(root.path()).expect("canonicalize root");
    let inside = root.path().join("Vol.01.cbz");
    std::fs::write(&inside, b"not a real archive").expect("write inside file");
    assert!(ensure_within_root(&canonical_root, &inside).is_ok());

    let target = outside.path().join("secret.cbz");
    std::fs::write(&target, b"secret").expect("write outside file");
    let link = root.path().join("escape.cbz");
    std::os::unix::fs::symlink(&target, &link).expect("create symlink");
    match ensure_within_root(&canonical_root, &link) {
        Err(ScanError::SymlinkEscape { path, .. }) => assert_eq!(path, link),
        other => panic!("expected SymlinkEscape, got {other:?}"),
    }
}

#[tokio::test]
async fn non_utf8_paths_survive_nul_separated_discovery() {
    let raw: &[u8] = b"plain.cbz\0bad-\xFF\xFE-name.cbz\0quote'\" and\nnewline.pdf\0";
    let mut paths = Vec::new();
    stream_nul_paths(raw, None, |path| paths.push(path))
        .await
        .expect("decode synthetic fd stream");
    assert_eq!(paths.len(), 3);
    assert_eq!(paths[0], PathBuf::from("plain.cbz"));
    assert_eq!(paths[1].as_os_str().as_bytes(), b"bad-\xFF\xFE-name.cbz");
    assert_eq!(paths[2], PathBuf::from("quote'\" and\nnewline.pdf"));
}

#[test]
fn stat_gate_skips_unchanged_files_and_detects_changes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("Vol.01.cbz");
    std::fs::write(&path, b"first").expect("write file");
    let fingerprint = FileFingerprint::from_path(&path).expect("fingerprint");

    let mut gate = StatGate::new();
    assert!(
        !gate.is_unchanged(&path, &fingerprint),
        "empty gate never skips"
    );
    gate.insert(path.clone(), fingerprint);
    assert!(gate.is_unchanged(&path, &fingerprint));
    assert_eq!(gate.len(), 1);

    std::fs::write(&path, b"second revision, longer").expect("rewrite file");
    let changed = FileFingerprint::from_path(&path).expect("fingerprint after change");
    assert!(
        !gate.is_unchanged(&path, &changed),
        "size change must invalidate"
    );
    assert_ne!(fingerprint, changed);
}

#[test]
fn classifier_separates_comic_zip_from_non_media_archives() {
    let dir = tempfile::tempdir().expect("tempdir");
    let comic = dir.path().join("Vol.01.cbz");
    write_zip(
        &comic,
        &[
            ("002.png", b"png"),
            ("001.jpg", b"jpg"),
            ("ComicInfo.xml", b"<ComicInfo/>"),
        ],
    );
    match classify_archive(&comic).expect("classify comic") {
        ArchiveClassification::Comic {
            format_id,
            pages,
            comic_info,
        } => {
            assert_eq!(format_id, "cbz");
            assert_eq!(pages, vec!["001.jpg".to_owned(), "002.png".to_owned()]);
            assert!(comic_info);
        }
        other => panic!("expected Comic, got {other:?}"),
    }

    let non_media = dir.path().join("photos.zip");
    write_zip(
        &non_media,
        &[("readme.txt", b"hello"), ("notes.md", b"# notes")],
    );
    match classify_archive(&non_media).expect("classify non-media") {
        ArchiveClassification::NonMedia { .. } => {}
        other => panic!("expected NonMedia, got {other:?}"),
    }

    let fb2 = dir.path().join("book.fb2.zip");
    write_zip(&fb2, &[("book.fb2", b"<FictionBook/>")]);
    match classify_archive(&fb2).expect("classify fb2 zip") {
        ArchiveClassification::FictionBook { format_id, entry } => {
            assert_eq!(format_id, "fb2");
            assert_eq!(entry, "book.fb2");
        }
        other => panic!("expected FictionBook, got {other:?}"),
    }

    let corrupt = dir.path().join("broken.zip");
    std::fs::write(&corrupt, b"PK\x03\x04 definitely not a zip").expect("write corrupt zip");
    assert!(classify_archive(&corrupt).is_err());
}

#[test]
fn classifier_recognizes_tar_comic_archives() {
    let dir = tempfile::tempdir().expect("tempdir");
    let archive_path = dir.path().join("Vol.02.tar");
    let file = std::fs::File::create(&archive_path).expect("create tar");
    let mut builder = tar::Builder::new(file);
    for name in ["page-1.png", "page-2.png"] {
        let data = b"image-bytes";
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, name, &data[..])
            .expect("append tar entry");
    }
    builder.finish().expect("finish tar");
    match classify_archive(&archive_path).expect("classify tar") {
        ArchiveClassification::Comic {
            format_id, pages, ..
        } => {
            assert_eq!(format_id, "cbt");
            assert_eq!(
                pages,
                vec!["page-1.png".to_owned(), "page-2.png".to_owned()]
            );
        }
        other => panic!("expected Comic, got {other:?}"),
    }
}

#[test]
fn progress_events_are_sse_json_ready() {
    let warning = ScanWarning::new(ScanWarningCode::EmptyRootAbort, "root reverted to empty");
    let value = serde_json::to_value(ScanProgress::warning(&warning)).expect("serialize");
    assert_eq!(value["type"], "warning");
    assert_eq!(value["code"], "empty_root_abort");

    let completed = serde_json::to_value(ScanProgress::ScanCompleted {
        discovered: 10,
        changed: 2,
        unchanged: 8,
        non_media: 1,
        aborted_roots: 0,
        duration_ms: 25,
    })
    .expect("serialize completed");
    assert_eq!(completed["type"], "scan_completed");
    assert_eq!(completed["changed"], 2);

    let stage = serde_json::to_value(ScanProgress::StageProgress {
        stage: ScanStage::Classify,
        processed: 5,
        total: 10,
    })
    .expect("serialize stage");
    assert_eq!(stage["stage"], "classify");

    // Discovery progress: unbounded total, growing "files found" count.
    let discovering = serde_json::to_value(ScanProgress::StageProgress {
        stage: ScanStage::Discover,
        processed: 7,
        total: 0,
    })
    .expect("serialize discovery stage");
    assert_eq!(discovering["stage"], "discover");
    assert_eq!(discovering["processed"], 7);
    assert_eq!(discovering["total"], 0);
}

#[test]
fn root_validation_rejects_missing_and_non_directory_roots() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("not-a-root.cbz");
    std::fs::write(&file, b"x").expect("write file");
    match validate_roots(&[file]) {
        Err(ScanError::RootNotDirectory { .. }) => {}
        other => panic!("expected RootNotDirectory, got {other:?}"),
    }
    match validate_roots(&[dir.path().join("missing")]) {
        Err(ScanError::RootMissing { .. }) => {}
        other => panic!("expected RootMissing, got {other:?}"),
    }
    assert!(matches!(
        validate_roots(&[]),
        Err(ScanError::NoRootsConfigured)
    ));
    let roots = validate_roots(&[dir.path().to_path_buf()]).expect("valid root");
    assert_eq!(roots.len(), 1);
}

#[tokio::test]
async fn scan_with_progress_streams_discovery_counts_before_files_discovered() {
    if !fd_available() {
        eprintln!("skipping fd discovery progress test: `fd` binary not on PATH");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    for name in ["Vol.01.cbz", "Vol.02.cbz", "Vol.03.pdf"] {
        write_zip(&root.join(name), &[("001.jpg", b"jpeg-bytes")]);
    }

    let scanner = FdScanner::new(ScanOptions::new([root.to_path_buf()]));
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let outcome = scanner
        .scan_with_progress(&StatGate::new(), None, Some(&sender))
        .await
        .expect("scan with progress");
    drop(sender);
    let mut events = Vec::new();
    while let Some(event) = receiver.recv().await {
        events.push(event);
    }

    assert!(
        matches!(events.first(), Some(ScanProgress::ScanStarted { .. })),
        "first event must be scan_started: {events:?}"
    );
    let discovery: Vec<(u64, u64)> = events
        .iter()
        .filter_map(|event| match event {
            ScanProgress::StageProgress {
                stage: ScanStage::Discover,
                processed,
                total,
            } => Some((*processed, *total)),
            _ => None,
        })
        .collect();
    assert!(
        !discovery.is_empty(),
        "discovery must stream at least one progress event before files_discovered: {events:?}"
    );
    assert!(
        discovery.iter().all(|(_, total)| *total == 0),
        "discovery total stays unknown (0) until fd finishes: {discovery:?}"
    );
    let counts: Vec<u64> = discovery.iter().map(|(processed, _)| *processed).collect();
    assert!(
        counts.windows(2).all(|pair| pair[0] <= pair[1]),
        "discovery counts must be monotonic: {counts:?}"
    );
    assert_eq!(
        counts.last().copied(),
        Some(outcome.stats.discovered),
        "the last discovery count reports the discovered total: {counts:?}"
    );
    let files_index = events
        .iter()
        .position(|event| matches!(event, ScanProgress::FilesDiscovered { .. }))
        .expect("files_discovered event");
    let last_discovery_index = events
        .iter()
        .rposition(|event| {
            matches!(
                event,
                ScanProgress::StageProgress {
                    stage: ScanStage::Discover,
                    ..
                }
            )
        })
        .expect("discovery stage event");
    assert!(
        last_discovery_index < files_index,
        "discovery progress must precede files_discovered: {events:?}"
    );
}

/// Discovery progress must not delay or duplicate the scan pipeline: the
/// events are purely additive on the existing SSE stream.
#[tokio::test]
async fn discovery_progress_events_keep_the_scan_pipeline_intact() {
    if !fd_available() {
        eprintln!("skipping fd discovery pipeline test: `fd` binary not on PATH");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_zip(&root.join("Vol.01.cbz"), &[("001.jpg", b"jpeg-bytes")]);
    let scanner = FdScanner::new(ScanOptions::new([root.to_path_buf()]));
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let outcome = scanner
        .scan_with_progress(&StatGate::new(), None, Some(&sender))
        .await
        .expect("scan with progress");
    drop(sender);
    let mut events = Vec::new();
    while let Some(event) = receiver.recv().await {
        events.push(event);
    }
    assert_eq!(outcome.stats.discovered, 1);
    assert_eq!(outcome.changed.len(), 1);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ScanProgress::FilesDiscovered { count } if *count == 1)),
        "files_discovered still reports the final count: {events:?}"
    );
}

#[tokio::test]
async fn fd_discovery_streams_files_then_stat_gate_skips_them() {
    if !fd_available() {
        eprintln!("skipping fd discovery test: `fd` binary not on PATH");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_zip(&root.join("Vol.01.cbz"), &[("001.jpg", b"jpeg-bytes")]);
    std::fs::write(root.join("notes.log"), b"ignored extension").expect("write log");
    std::fs::create_dir(root.join("nested")).expect("mkdir");
    std::fs::write(root.join("nested").join("book.pdf"), b"pdf").expect("write pdf");
    std::fs::write(root.join(".hidden.cbz"), b"hidden").expect("write hidden");

    let scanner = FdScanner::new(ScanOptions::new([root.to_path_buf()]));
    let first = scanner
        .scan(&StatGate::new(), None)
        .await
        .expect("first scan");
    assert_eq!(first.roots.len(), 1);
    assert_eq!(
        first.stats.discovered, 2,
        "extension filter excludes .txt and hidden files"
    );
    assert_eq!(first.changed.len(), 2);
    assert!(first.unchanged.is_empty());
    assert!(first.aborted_roots.is_empty());
    assert!(
        first.warnings.is_empty(),
        "unexpected warnings: {:?}",
        first.warnings
    );

    let mut gate = StatGate::new();
    for file in &first.changed {
        gate.insert(file.path.clone(), file.fingerprint);
    }
    let second = scanner.scan(&gate, None).await.expect("second scan");
    assert_eq!(second.changed.len(), 0);
    assert_eq!(second.unchanged.len(), 2);
    assert_eq!(second.stats.unchanged, 2);
}

#[tokio::test]
async fn scan_outcome_reports_empty_root_abort_for_populated_root() {
    if !fd_available() {
        eprintln!("skipping empty-root scan test: `fd` binary not on PATH");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().to_path_buf();
    let canonical = std::fs::canonicalize(&root).expect("canonicalize");
    let options = ScanOptions::new([root]).with_root_baseline(canonical.clone(), 7);
    let scanner = FdScanner::new(options);
    let outcome = scanner
        .scan(&StatGate::new(), None)
        .await
        .expect("scan empty root");
    assert!(outcome.changed.is_empty());
    assert_eq!(outcome.aborted_roots.len(), 1);
    assert_eq!(outcome.aborted_roots[0].root, canonical);
    assert_eq!(outcome.aborted_roots[0].existing_works, 7);
    assert!(
        outcome
            .warnings
            .iter()
            .any(|warning| warning.code == ScanWarningCode::EmptyRootAbort)
    );
}
