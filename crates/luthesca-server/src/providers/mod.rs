//! Content providers: the C.1 seam (`InitialIMPL.md` §A.1.8).
//!
//! v1 ships exactly one provider, [`LocalFilesystemProvider`], which serves
//! content from the configured library roots and nothing else. The
//! [`ContentProvider`] trait is the seam `ao3instance` and other external
//! connectors plug into later without touching the catalog, media routes or
//! reading-progress code: the server only ever asks a provider for
//! `external_id`-keyed metadata, covers, chapter HTML and page bytes.
//!
//! [`LocalFilesystemProvider`] never trusts its input. Every `external_id` is
//! mapped to a path below a root that was canonicalized at construction, and
//! the resolved path is canonicalized again before use:
//!
//! * `..` components are rejected before touching the filesystem (defense in
//!   depth, mirroring the Zip-Slip rule in threat T2);
//! * the canonical target must be contained in one of the configured roots
//!   (threat T3, "symlink escape during scan");
//! * with `follow_symlinks: false` (the reference default) any symlink traded
//!   on the way to the target is rejected even when it stays inside the root.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use parking_lot::RwLock;

/// A fetched cover image: the bytes plus the provider's best content type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverBytes {
    pub bytes: Vec<u8>,
    /// `image/jpeg`, `image/png`, ...; `None` when the provider cannot say and
    /// the caller must sniff the magic bytes.
    pub mime: Option<String>,
}

/// One work as listed by a provider (`list_works`). Local discovery is the
/// scanner's job, so only external connectors need this.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProviderWork {
    pub external_id: String,
    pub title: String,
    pub author: Option<String>,
    pub series_title: Option<String>,
    /// `manga` | `novel` | `book`, matching the `works.media_type` CHECK.
    pub media_type: Option<String>,
    pub chapter_count: u32,
    pub page_count: u32,
}

/// External metadata for one work; every optional field is genuinely optional
/// on connector sources, and unknown values stay `None` instead of guessing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProviderMetadata {
    pub external_id: String,
    pub title: String,
    pub author: Option<String>,
    pub series_title: Option<String>,
    pub series_order: Option<f64>,
    pub summary: Option<String>,
    pub language: Option<String>,
    pub chapter_count: u32,
    pub page_count: u32,
}

impl ProviderMetadata {
    /// Minimal metadata built from a work's `external_id` and title.
    pub fn new(external_id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            external_id: external_id.into(),
            title: title.into(),
            ..Self::default()
        }
    }
}

/// The Rust seam a future `ao3instance` connector implements (C.1).
///
/// `list_works` and `fetch_metadata` have conservative defaults because a
/// connector that only streams content can leave them unimplemented; the three
/// content fetches are required so every provider can serve a reader.
#[async_trait]
pub trait ContentProvider: Send + Sync {
    /// Stable provider id, e.g. `"local"` or `"ao3instance"`.
    fn kind(&self) -> &'static str;

    /// Enumerates the provider's works. Default: unsupported (local discovery
    /// is the `fd` scanner's job).
    async fn list_works(&self) -> Result<Vec<ProviderWork>> {
        bail!("provider {} does not support list_works", self.kind())
    }

    /// Fetches metadata for one work. Default: absent.
    async fn fetch_metadata(&self, _external_id: &str) -> Result<Option<ProviderMetadata>> {
        Ok(None)
    }

    /// Fetches the work's cover art, if it has any.
    async fn fetch_cover(&self, external_id: &str) -> Result<Option<CoverBytes>>;

    /// Fetches one chapter as HTML/text for the sanitizing text pipeline.
    async fn fetch_chapter_html(&self, external_id: &str, chapter_idx: u32) -> Result<String>;

    /// Fetches the raw bytes of one page for the fixed-page pipeline.
    async fn fetch_page_bytes(&self, external_id: &str, page_idx: u32) -> Result<Vec<u8>>;
}

/// Validated filesystem access for local works.
///
/// Construction canonicalizes every root; calls resolve and re-canonicalize a
/// single path inside a root. Used by the cover pipeline (and later media
/// routes) as the only sanctioned way to open a catalog file.
#[derive(Debug, Clone)]
pub struct LocalFilesystemProvider {
    roots: Vec<PathBuf>,
    follow_symlinks: bool,
}

/// Extensions that make a directory entry a page image for `img_dir` works and
/// a candidate cover art file for [`LocalFilesystemProvider::fetch_cover`].
const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "avif", "gif", "jxl", "bmp", "tif", "tiff",
];

/// Extensions served as raw chapter text by the local provider. Format
/// adapters own real EPUB/PDF/MOBI extraction; these are the plain files.
const TEXT_EXTENSIONS: &[&str] = &["html", "htm", "xhtml", "txt", "md", "markdown"];

impl LocalFilesystemProvider {
    /// Builds a provider over `roots`.
    ///
    /// Every root must already exist and be a directory; it is canonicalized
    /// here once so later containment checks compare canonical paths only.
    pub fn new<P, I>(roots: I, follow_symlinks: bool) -> Result<Self>
    where
        P: AsRef<Path>,
        I: IntoIterator<Item = P>,
    {
        let mut canonical_roots: Vec<PathBuf> = Vec::new();
        for root in roots {
            let root = root.as_ref();
            let canonical = std::fs::canonicalize(root)
                .with_context(|| format!("library root {} does not exist", root.display()))?;
            let metadata = std::fs::metadata(&canonical)
                .with_context(|| format!("library root {} is not readable", canonical.display()))?;
            if !metadata.is_dir() {
                bail!("library root {} is not a directory", canonical.display());
            }
            if !canonical_roots.contains(&canonical) {
                canonical_roots.push(canonical);
            }
        }
        if canonical_roots.is_empty() {
            bail!("local content provider needs at least one library root");
        }
        Ok(Self {
            roots: canonical_roots,
            follow_symlinks,
        })
    }

    /// The canonicalized roots this provider may read from.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Whether symlinks are followed (always bounded by root containment).
    pub fn follows_symlinks(&self) -> bool {
        self.follow_symlinks
    }

    /// Resolves an `external_id` to a canonical path inside a configured root.
    ///
    /// Relative ids are tried under every root in order (first existing match
    /// wins); absolute ids must already live inside one root. Any resolved path
    /// outside every root is rejected, as is a symlink component when symlinks
    /// are not followed.
    pub fn resolve(&self, external_id: &str) -> Result<PathBuf> {
        if external_id.is_empty() {
            bail!("empty content id");
        }
        if external_id.contains('\0') {
            bail!("content id contains a NUL byte");
        }
        let requested = Path::new(external_id);
        reject_untrusted_components(requested)?;

        if requested.is_absolute() {
            let canonical = canonicalize(requested)?;
            let root = self.root_containing(&canonical)?;
            self.check_symlinks(root, requested, &canonical)?;
            return Ok(canonical);
        }

        // Relative ids are interpreted against each root; the first root that
        // actually holds the path wins, which lets callers store ids that are
        // root-relative without knowing the root at call time.
        let mut last_error = None;
        for root in &self.roots {
            let candidate = lexical_join(root, requested);
            if !candidate.exists() {
                continue;
            }
            match canonicalize(&candidate) {
                Ok(canonical) => {
                    if !canonical.starts_with(root) {
                        last_error = Some(anyhow::anyhow!(
                            "content id {external_id:?} escapes library root {}",
                            root.display()
                        ));
                        continue;
                    }
                    self.check_symlinks(root, &candidate, &canonical)?;
                    return Ok(canonical);
                }
                Err(error) => last_error = Some(error),
            }
        }
        match last_error {
            Some(error) => Err(error),
            None => bail!("content id {external_id:?} is not present in any library root"),
        }
    }

    /// True when `path` (already on disk) canonicalizes inside one of the
    /// roots. Used by the scanner/cover pipeline to validate `fd` output.
    pub fn contains_path(&self, path: &Path) -> bool {
        let Ok(canonical) = std::fs::canonicalize(path) else {
            return false;
        };
        self.roots.iter().any(|root| canonical.starts_with(root))
    }

    /// Reads a whole file through a blocking worker (covers and small pages),
    /// after the same containment checks as [`Self::resolve`].
    pub async fn read_file(&self, external_id: &str) -> Result<Vec<u8>> {
        let path = self.resolve(external_id)?;
        tokio::task::spawn_blocking(move || {
            std::fs::read(&path).with_context(|| format!("failed to read {}", path.display()))
        })
        .await
        .context("content read worker panicked")?
    }

    /// Returns the sorted page-image names of an `img_dir`-style work.
    pub fn list_page_images(&self, external_id: &str) -> Result<Vec<PathBuf>> {
        let directory = self.resolve(external_id)?;
        if !directory.is_dir() {
            bail!("content id {external_id:?} is not a directory work");
        }
        let mut pages = image_entries(&directory)?;
        pages.sort_by(|left, right| natural_cmp(left, right));
        Ok(pages)
    }

    fn root_containing(&self, canonical: &Path) -> Result<&Path> {
        self.roots
            .iter()
            .find(|root| canonical.starts_with(root))
            .map(PathBuf::as_path)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "content path {} escapes every configured library root",
                    canonical.display()
                )
            })
    }

    /// Rejects a symlink anywhere between `root` and `candidate` unless the
    /// provider was told to follow symlinks (containment still applies then).
    fn check_symlinks(&self, root: &Path, candidate: &Path, canonical: &Path) -> Result<()> {
        if self.follow_symlinks {
            return Ok(());
        }
        let Ok(relative) = candidate.strip_prefix(root) else {
            bail!(
                "content path {} is not under library root {}",
                candidate.display(),
                root.display()
            );
        };
        let mut walked = root.to_path_buf();
        for component in relative.components() {
            walked.push(component);
            let metadata = std::fs::symlink_metadata(&walked)
                .with_context(|| format!("failed to inspect {}", walked.display()))?;
            if metadata.file_type().is_symlink() {
                bail!(
                    "content path {} traverses symlink {} (follow_symlinks = false)",
                    canonical.display(),
                    walked.display()
                );
            }
        }
        Ok(())
    }
}

#[async_trait]
impl ContentProvider for LocalFilesystemProvider {
    fn kind(&self) -> &'static str {
        "local"
    }

    async fn fetch_metadata(&self, external_id: &str) -> Result<Option<ProviderMetadata>> {
        let path = self.resolve(external_id)?;
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            return Ok(None);
        };
        Ok(Some(ProviderMetadata::new(external_id, stem)))
    }

    async fn fetch_cover(&self, external_id: &str) -> Result<Option<CoverBytes>> {
        let path = self.resolve(external_id)?;
        if path.is_dir() {
            // `img_dir` works use the first naturally-sorted page as the cover.
            let mut covers = image_entries(&path)?;
            covers.sort_by(|left, right| natural_cmp(left, right));
            let Some(cover) = covers.first() else {
                return Ok(None);
            };
            return Ok(Some(read_cover(cover.clone()).await?));
        }
        if !is_image(&path) {
            // Archive/EPUB/PDF covers are extracted by their `FormatAdapter`;
            // the local provider only serves plain image files.
            return Ok(None);
        }
        Ok(Some(read_cover(path).await?))
    }

    async fn fetch_chapter_html(&self, external_id: &str, chapter_idx: u32) -> Result<String> {
        let path = self.resolve(external_id)?;
        if !path.is_file() || !has_extension(&path, TEXT_EXTENSIONS) {
            bail!(
                "local provider cannot extract chapter text from {} \
                 (format adapters own that pipeline)",
                path.display()
            );
        }
        if chapter_idx > 1 {
            bail!(
                "plain file {} has a single chapter (requested {chapter_idx})",
                path.display()
            );
        }
        let bytes = tokio::task::spawn_blocking(move || std::fs::read(&path))
            .await
            .context("chapter read worker panicked")??;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn fetch_page_bytes(&self, external_id: &str, page_idx: u32) -> Result<Vec<u8>> {
        let path = self.resolve(external_id)?;
        if path.is_dir() {
            let mut pages = image_entries(&path)?;
            pages.sort_by(|left, right| natural_cmp(left, right));
            let page = pages.get(page_idx as usize).cloned().ok_or_else(|| {
                anyhow::anyhow!(
                    "page {page_idx} is out of range for {} ({} pages)",
                    path.display(),
                    pages.len()
                )
            })?;
            return Ok(tokio::task::spawn_blocking(move || std::fs::read(page))
                .await
                .context("page read worker panicked")??);
        }
        if page_idx != 0 || !is_image(&path) {
            bail!(
                "local provider serves single-image works only ({} page {page_idx})",
                path.display()
            );
        }
        Ok(tokio::task::spawn_blocking(move || std::fs::read(&path))
            .await
            .context("page read worker panicked")??)
    }
}

/// A small, cheap-to-clone registry of content providers keyed by [`kind`].
///
/// A.1 registers only the local provider; C.1 adds connector providers here
/// without changing any caller. Duplicate registrations replace the previous
/// provider (a connector row reload should not fail).
#[derive(Clone, Default)]
pub struct ProviderRegistry {
    providers: Arc<RwLock<HashMap<String, Arc<dyn ContentProvider>>>>,
}

impl std::fmt::Debug for ProviderRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderRegistry")
            .field("kinds", &self.kinds())
            .finish()
    }
}

impl ProviderRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers (or replaces) `provider` under its `kind()`.
    pub fn register(&self, provider: Arc<dyn ContentProvider>) -> Option<Arc<dyn ContentProvider>> {
        self.providers
            .write()
            .insert(provider.kind().to_string(), provider)
    }

    /// Looks a provider up by kind.
    pub fn get(&self, kind: &str) -> Option<Arc<dyn ContentProvider>> {
        self.providers.read().get(kind).cloned()
    }

    /// The registered provider kinds, sorted for deterministic diagnostics.
    pub fn kinds(&self) -> Vec<String> {
        let mut kinds: Vec<String> = self.providers.read().keys().cloned().collect();
        kinds.sort();
        kinds
    }

    /// Number of registered providers.
    pub fn len(&self) -> usize {
        self.providers.read().len()
    }

    /// Whether no provider is registered.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

// ---------------------------------------------------------------------------
// Path helpers
// ---------------------------------------------------------------------------

/// Rejects inputs the provider must never interpret: absolute roots, `..`,
/// Windows-style prefixes (irrelevant on Linux but harmless to refuse) and
/// leading drive markers that would silently re-root a join.
fn reject_untrusted_components(path: &Path) -> Result<()> {
    for component in path.components() {
        match component {
            Component::ParentDir => bail!(
                "content id {:?} contains a parent-directory component",
                path.display()
            ),
            Component::Prefix(_) => bail!(
                "content id {:?} contains an unsupported path prefix",
                path.display()
            ),
            Component::RootDir | Component::CurDir | Component::Normal(_) => {}
        }
    }
    Ok(())
}

/// Joins `path` onto `root` while dropping `.` components, so the pre-canonical
/// path and the canonical path are directly comparable for symlink detection.
fn lexical_join(root: &Path, path: &Path) -> PathBuf {
    let mut joined = root.to_path_buf();
    for component in path.components() {
        match component {
            Component::Normal(part) => joined.push(part),
            Component::ParentDir => joined.push(".."),
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    joined
}

/// Canonicalizes with a context-carrying error instead of a bare OS error.
fn canonicalize(path: &Path) -> Result<PathBuf> {
    std::fs::canonicalize(path).with_context(|| format!("cannot resolve {}", path.display()))
}

/// The image files directly inside `directory`, natural-sort order pending.
fn image_entries(directory: &Path) -> Result<Vec<PathBuf>> {
    let mut entries = Vec::new();
    let read = std::fs::read_dir(directory)
        .with_context(|| format!("cannot list {}", directory.display()))?;
    for entry in read {
        let entry = entry.with_context(|| format!("cannot list {}", directory.display()))?;
        let path = entry.path();
        if is_image(&path) && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            entries.push(path);
        }
    }
    Ok(entries)
}

/// Whether `path` has a supported raster-image extension.
fn is_image(path: &Path) -> bool {
    has_extension(path, IMAGE_EXTENSIONS)
}

/// Case-insensitive extension membership test.
fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            let extension = extension.to_ascii_lowercase();
            extensions.contains(&extension.as_str())
        })
}

/// Reads a cover file and names its MIME type from the sniffed magic bytes, so
/// an extension-less or mislabelled image still gets a usable content type.
async fn read_cover(path: PathBuf) -> Result<CoverBytes> {
    let bytes = tokio::task::spawn_blocking(move || std::fs::read(&path))
        .await
        .context("cover read worker panicked")??;
    let mime = image::guess_format(&bytes)
        .ok()
        .map(|format| format.to_mime_type().to_string());
    Ok(CoverBytes { bytes, mime })
}

/// Natural-sort comparator so `page2.jpg` orders before `page10.jpg`.
fn natural_cmp(left: &Path, right: &Path) -> std::cmp::Ordering {
    let left = left
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let right = right
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    natural_compare(left, right)
}

/// Compares two strings, treating digit runs as numbers (`Ch. 2` < `Ch. 10`).
fn natural_compare(left: &str, right: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let left_bytes = left.as_bytes();
    let right_bytes = right.as_bytes();
    let (mut left_idx, mut right_idx) = (0, 0);
    while left_idx < left_bytes.len() && right_idx < right_bytes.len() {
        let (left_digit, right_digit) = (
            left_bytes[left_idx].is_ascii_digit(),
            right_bytes[right_idx].is_ascii_digit(),
        );
        if left_digit && right_digit {
            let left_end = digit_run_end(left_bytes, left_idx);
            let right_end = digit_run_end(right_bytes, right_idx);
            let left_number = left[left_idx..left_end].trim_start_matches('0');
            let right_number = right[right_idx..right_end].trim_start_matches('0');
            let ordering = left_number
                .len()
                .cmp(&right_number.len())
                .then_with(|| left_number.cmp(right_number));
            if ordering != Ordering::Equal {
                return ordering;
            }
            left_idx = left_end;
            right_idx = right_end;
        } else {
            let ordering = left_bytes[left_idx].cmp(&right_bytes[right_idx]);
            if ordering != Ordering::Equal {
                return ordering;
            }
            left_idx += 1;
            right_idx += 1;
        }
    }
    (left_bytes.len() - left_idx).cmp(&(right_bytes.len() - right_idx))
}

/// End index (exclusive) of the digit run starting at `start`.
fn digit_run_end(bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixtures {
        _directory: tempfile::TempDir,
        root: PathBuf,
        outside: PathBuf,
    }

    fn fixtures() -> Fixtures {
        let directory = tempfile::tempdir().expect("temp dir");
        let root = directory.path().join("library");
        let outside = directory.path().join("outside");
        std::fs::create_dir_all(root.join("pages")).expect("root pages dir");
        std::fs::create_dir_all(&outside).expect("outside dir");
        std::fs::write(root.join("book.txt"), "hello").expect("text file");
        std::fs::write(root.join("pages/page2.jpg"), [0x02]).expect("page 2");
        std::fs::write(root.join("pages/page10.jpg"), [0x10]).expect("page 10");
        std::fs::write(outside.join("secret.txt"), "secret").expect("secret");
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("escape.txt"))
            .expect("escape symlink");
        std::os::unix::fs::symlink(root.join("book.txt"), root.join("inside-link.txt"))
            .expect("inside symlink");
        Fixtures {
            _directory: directory,
            root,
            outside,
        }
    }

    #[test]
    fn rejects_missing_roots() {
        let directory = tempfile::tempdir().expect("temp dir");
        let missing = directory.path().join("missing");
        assert!(LocalFilesystemProvider::new([missing], false).is_err());
        assert!(LocalFilesystemProvider::new(std::iter::empty::<PathBuf>(), false).is_err());
    }

    #[test]
    fn path_escape_is_rejected() {
        let fixtures = fixtures();
        let provider =
            LocalFilesystemProvider::new([&fixtures.root], false).expect("provider over root");

        // Happy path: root-relative and absolute ids inside the root resolve.
        assert_eq!(
            provider.resolve("book.txt").expect("relative"),
            std::fs::canonicalize(fixtures.root.join("book.txt")).expect("canonical")
        );
        assert!(
            provider
                .resolve(fixtures.root.join("book.txt").to_str().expect("utf8"))
                .is_ok()
        );

        // Parent traversal, outside absolute paths and symlink escapes all fail.
        assert!(provider.resolve("../outside/secret.txt").is_err());
        assert!(
            provider
                .resolve(fixtures.outside.join("secret.txt").to_str().expect("utf8"))
                .is_err()
        );
        assert!(
            provider.resolve("escape.txt").is_err(),
            "a symlink leading outside the root must be rejected"
        );
        assert!(
            provider.resolve("inside-link.txt").is_err(),
            "follow_symlinks = false rejects even in-root symlinks"
        );
        assert!(provider.resolve("").is_err());
        assert!(provider.resolve("book.txt\0.jpg").is_err());
        assert!(!provider.contains_path(&fixtures.outside.join("secret.txt")));
        assert!(provider.contains_path(&fixtures.root.join("book.txt")));
    }

    #[test]
    fn follow_symlinks_stays_contained() {
        let fixtures = fixtures();
        let following = LocalFilesystemProvider::new([&fixtures.root], true).expect("provider");

        // In-root symlink is allowed when following; escaping one still is not.
        assert!(following.resolve("inside-link.txt").is_ok());
        assert!(following.resolve("escape.txt").is_err());
        assert!(
            following
                .resolve(fixtures.outside.join("secret.txt").to_str().expect("utf8"))
                .is_err()
        );

        // The root itself is canonicalized, so a symlinked root still works.
        let linked_root = fixtures.root.parent().expect("parent").join("root-link");
        std::os::unix::fs::symlink(&fixtures.root, &linked_root).expect("root symlink");
        let provider = LocalFilesystemProvider::new([&linked_root], false)
            .expect("provider over symlink root");
        assert_eq!(provider.roots().len(), 1);
        assert!(!provider.roots()[0].ends_with("root-link"));
        assert!(provider.resolve("book.txt").is_ok());
    }

    #[test]
    fn natural_sort_orders_numeric_runs() {
        assert_eq!(
            natural_compare("page2.jpg", "page10.jpg"),
            std::cmp::Ordering::Less
        );
        assert_eq!(
            natural_compare("page10.jpg", "page2.jpg"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            natural_compare("page2.jpg", "page2.jpg"),
            std::cmp::Ordering::Equal
        );
    }

    #[tokio::test]
    async fn local_provider_serves_images_and_text() {
        let fixtures = fixtures();
        let provider =
            LocalFilesystemProvider::new([&fixtures.root], false).expect("provider over root");

        let pages = provider.list_page_images("pages").expect("page list");
        assert_eq!(pages.len(), 2);
        assert!(pages[0].ends_with("page2.jpg"), "natural order");

        // fetch_page_bytes uses natural order too (index 0 is page 2).
        assert_eq!(
            provider.fetch_page_bytes("pages", 0).await.expect("page 0"),
            vec![0x02]
        );
        assert_eq!(
            provider.fetch_page_bytes("pages", 1).await.expect("page 1"),
            vec![0x10]
        );
        assert!(provider.fetch_page_bytes("pages", 2).await.is_err());

        // A directory work's cover is its first natural page.
        let cover = provider
            .fetch_cover("pages")
            .await
            .expect("cover")
            .expect("directory cover");
        assert_eq!(cover.bytes, vec![0x02]);

        assert_eq!(
            provider
                .fetch_chapter_html("book.txt", 1)
                .await
                .expect("text"),
            "hello"
        );
        assert!(provider.fetch_chapter_html("book.txt", 2).await.is_err());
        assert_eq!(
            provider.read_file("book.txt").await.expect("read"),
            b"hello".to_vec()
        );

        let metadata = provider
            .fetch_metadata("book.txt")
            .await
            .expect("metadata")
            .expect("metadata row");
        assert_eq!(metadata.title, "book");
    }

    #[test]
    fn registry_registers_by_kind() {
        let fixtures = fixtures();
        let provider: Arc<dyn ContentProvider> =
            Arc::new(LocalFilesystemProvider::new([&fixtures.root], false).expect("provider"));
        let registry = ProviderRegistry::new();
        assert!(registry.is_empty());
        registry.register(provider);
        assert_eq!(registry.len(), 1);
        assert_eq!(registry.kinds(), vec!["local".to_string()]);
        assert_eq!(
            registry.get("local").map(|provider| provider.kind()),
            Some("local")
        );
        assert!(registry.get("ao3instance").is_none());
    }
}
