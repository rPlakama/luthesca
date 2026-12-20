//! Contract, registry, matrix and payload tests for the shared format API.

use std::path::Path;
use std::sync::Arc;

use super::*;

struct FakeAdapter {
    id: &'static str,
    pipeline: RenderPipeline,
}

#[async_trait::async_trait]
impl FormatAdapter for FakeAdapter {
    fn format_id(&self) -> &'static str {
        self.id
    }

    fn pipeline(&self) -> RenderPipeline {
        self.pipeline
    }

    async fn inspect(&self, _path: &Path) -> FormatResult<InspectedWork> {
        Ok(InspectedWork::new(self.id, self.pipeline, "Fake"))
    }
}

fn fake(id: &'static str, pipeline: RenderPipeline) -> Arc<dyn FormatAdapter> {
    Arc::new(FakeAdapter { id, pipeline })
}

#[test]
fn format_matrix_matches_works_check_constraint() {
    // Pin the works.format CHECK constraint from migrations_library.
    let expected = [
        "azw3", "cb7", "cbr", "cbt", "cbz", "djvu", "docx", "epub", "epub_fxl", "fb2", "html",
        "img_dir", "md", "mobi", "odt", "pdf", "rtf", "txt", "xps",
    ];
    let mut actual: Vec<&str> = FORMAT_MATRIX.iter().map(|spec| spec.format_id).collect();
    actual.sort_unstable();
    assert_eq!(actual, expected);
    let mut extensions: Vec<&str> = FORMAT_MATRIX
        .iter()
        .flat_map(|spec| spec.extensions.iter().copied())
        .collect();
    extensions.sort_unstable();
    let mut deduped = extensions.clone();
    deduped.dedup();
    assert_eq!(
        extensions, deduped,
        "each extension maps to exactly one format"
    );
}

#[test]
fn every_matrix_extension_is_discovered_and_resolves_back() {
    for spec in FORMAT_MATRIX {
        for extension in spec.extensions {
            assert!(
                SCAN_EXTENSIONS.contains(extension),
                "fd extension list is missing {extension}"
            );
            assert_eq!(format_id_for_extension(extension), Some(spec.format_id));
        }
    }
    for extension in RASTER_IMAGE_EXTENSIONS {
        assert!(SCAN_EXTENSIONS.contains(extension));
        assert!(is_raster_image_extension(extension));
        assert_eq!(format_id_for_extension(extension), None);
    }
    assert_eq!(pipeline_for_format_id("pdf"), Some(RenderPipeline::Pages));
    assert_eq!(pipeline_for_format_id("epub"), Some(RenderPipeline::Text));
    assert_eq!(
        pipeline_for_format_id("epub_fxl"),
        Some(RenderPipeline::Pages)
    );
    assert_eq!(format_spec("nope"), None);
}

#[test]
fn registry_maps_format_extension_alias_and_magic() {
    let registry = Registry::new();
    assert!(registry.is_empty());
    let pages = fake("cbz", RenderPipeline::Pages);
    assert!(registry.register(Arc::clone(&pages)));
    assert_eq!(registry.len(), 1);
    assert!(registry.get_by_format_id("cbz").is_some());
    assert!(registry.get_by_extension("CBZ").is_some());
    assert!(
        registry.get_by_extension(".Zip").is_none(),
        "zip is classifier territory"
    );
    assert_eq!(
        registry
            .get_by_path(Path::new("/library/Vol.01.cbz"))
            .map(|a| a.format_id()),
        Some("cbz")
    );
    assert!(registry.get_by_path(Path::new("/library/cover")).is_none());

    // Content-detected formats may register no extension (img_dir).
    let images = fake("img_dir", RenderPipeline::Pages);
    assert!(!registry.register(Arc::clone(&images)));
    assert!(registry.get_by_format_id("img_dir").is_some());

    registry.register_alias("epub_fxl", Arc::clone(&pages));
    assert!(registry.get_by_format_id("epub_fxl").is_some());

    registry.register_extension(".custom", Arc::clone(&images));
    assert!(registry.get_by_extension("custom").is_some());

    registry.register_magic(b"", Arc::clone(&pages));
    assert!(
        registry.get_by_magic(b"anything").is_none(),
        "empty magic must be ignored"
    );
    registry.register_magic(b"PK\x03\x04", Arc::clone(&pages));
    registry.register_magic(b"Rar!\x1a\x07", Arc::clone(&images));
    assert_eq!(
        registry
            .get_by_magic(b"PK\x03\x04rest")
            .map(|a| a.format_id()),
        Some("cbz")
    );
    assert_eq!(
        registry
            .get_by_magic(b"Rar!\x1a\x07\x00")
            .map(|a| a.format_id()),
        Some("img_dir")
    );
    assert!(registry.get_by_magic(b"plain text").is_none());
    assert_eq!(registry.format_ids(), vec!["cbz", "epub_fxl", "img_dir"]);
}

#[tokio::test]
async fn default_trait_methods_reject_the_opposite_pipeline() {
    let pages = fake("cbz", RenderPipeline::Pages);
    let work = WorkRecord::new("w", "cbz", RenderPipeline::Pages, "/tmp/x.cbz");
    let error = pages
        .read_chapter(&work, 1)
        .await
        .expect_err("pages adapter must not serve chapters");
    assert!(matches!(
        error,
        FormatError::WrongPipeline {
            requested: RenderPipeline::Text,
            ..
        }
    ));

    let text = fake("epub", RenderPipeline::Text);
    let work = WorkRecord::new("w", "epub", RenderPipeline::Text, "/tmp/x.epub");
    let error = text
        .read_page(&work, 0, &AcceptCaps::browser())
        .await
        .expect_err("text adapter must not serve pages");
    assert!(matches!(
        error,
        FormatError::WrongPipeline {
            requested: RenderPipeline::Pages,
            ..
        }
    ));
}

#[test]
fn accept_caps_parse_and_supports() {
    let browser = AcceptCaps::browser();
    assert!(browser.webp);
    assert!(!browser.avif);
    assert_eq!(AcceptCaps::default(), browser);
    assert_eq!(AcceptCaps::parse(None), browser);
    assert_eq!(
        AcceptCaps::parse(Some("text/html")),
        browser,
        "no image range -> baseline"
    );

    let modern = AcceptCaps::parse(Some(
        "image/avif,image/webp,image/jxl,image/png,image/svg+xml,*/*;q=0.8",
    ));
    assert!(modern.webp && modern.avif && modern.jxl && modern.png);
    assert!(
        modern.gif && modern.jpeg,
        "a q>0 */* or image/* wildcard accepts every image format"
    );
    assert!(modern.supports(MIME_WEBP));
    assert!(modern.supports("image/jxl"));
    assert!(
        !modern.supports("image/tiff"),
        "unknown image types must be transcoded"
    );

    let png_only = AcceptCaps::parse(Some("image/png;q=1.0, image/webp;q=0"));
    assert!(png_only.png);
    assert!(!png_only.webp);
    assert!(!png_only.supports(MIME_WEBP));
    assert_eq!(png_only.preferred_image_mime(), MIME_PNG);

    assert!(AcceptCaps::browser().supports("text/html"));
}

#[test]
fn natural_sort_orders_numbers_as_numbers() {
    let mut names = [
        "Ch. 10.cbz",
        "Ch. 2.cbz",
        "ch1.cbz",
        "ch10.cbz",
        "Ch. 1.cbz",
    ];
    names.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(
        names,
        [
            "Ch. 1.cbz",
            "Ch. 2.cbz",
            "Ch. 10.cbz",
            "ch1.cbz",
            "ch10.cbz"
        ]
    );
    let mut pages = vec!["010.jpg", "9.jpg", "001.jpg", "10.jpg"];
    pages.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(pages, ["001.jpg", "9.jpg", "10.jpg", "010.jpg"]);
    assert_eq!(natural_cmp("chapter", "chapter"), std::cmp::Ordering::Equal);
}

#[test]
fn render_pipeline_ids_round_trip() {
    assert_eq!(RenderPipeline::Pages.as_str(), "pages");
    assert_eq!(RenderPipeline::Text.to_string(), "text");
    assert_eq!(pipeline_for_format_id("txt"), Some(RenderPipeline::Text));
}

#[test]
fn filename_title_cleaning_matches_documented_algorithm() {
    // §5.3 of docs/moontier/expected-metadata.md: drop [...] and (...) groups,
    // decode `_` as a space, collapse whitespace and trim separators.
    let cases = [
        (
            "Blood on the Tracks v01 (2020) (Digital) (LuCaZ)",
            "Blood on the Tracks v01",
        ),
        (
            "The Boxer 001 (2020) (Digital) (YameteOnii-sama)",
            "The Boxer 001",
        ),
        ("Vol. 81 [Caps. 001 - 005]", "Vol. 81"),
        (
            "Golden Kamuy - Satoru Noda - Vol. 1",
            "Golden Kamuy - Satoru Noda - Vol. 1",
        ),
        (
            "HighQualitySoftwareEnginnering",
            "HighQualitySoftwareEnginnering",
        ),
        // Trailing space before the extension must be trimmed, not preserved.
        ("Trigun Maximum - Volume 01 ", "Trigun Maximum - Volume 01"),
        ("_Leading and trailing_", "Leading and trailing"),
        ("Todo_[_]List", "Todo List"),
        // Only tags: nothing survives, so the raw stem is kept.
        ("[Only Tags] (2020)", "[Only Tags] (2020)"),
        // Unbalanced brackets must not swallow the remainder.
        (
            "Sentenced to Be a Hero - Volume 07 [Yen Press][Kob_translated",
            "Sentenced to Be a Hero - Volume 07 [Kob translated",
        ),
    ];
    for (raw, expected) in cases {
        assert_eq!(clean_filename_title(raw), expected, "raw stem: {raw:?}");
    }
    assert_eq!(
        filename_title_fallback(Path::new("/books/Some Novel v01 (2020).epub")),
        "Some Novel v01"
    );
    assert_eq!(
        filename_title_fallback(Path::new("/books/ .epub")),
        "Untitled"
    );
}
