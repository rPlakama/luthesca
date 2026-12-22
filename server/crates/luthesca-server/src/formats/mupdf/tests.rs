//! Fixture tests for the in-process MuPDF adapter (PDF + XPS).

use super::*;
use crate::formats::types::MIME_WEBP;
use std::io::Write;

fn write_fixture(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).expect("fixture write");
    path
}

/// Build a minimal valid PDF with one Helvetica text line per page.
fn build_pdf(pages: &[&str], outline_title: Option<&str>) -> Vec<u8> {
    let page_count = pages.len();
    let font_id = 3 + page_count * 2;
    let outline_id = font_id + 1;
    let outline_item_id = font_id + 2;
    let mut objects: Vec<String> = Vec::new();
    let catalog_extra = if outline_title.is_some() {
        format!(" /Outlines {outline_id} 0 R")
    } else {
        String::new()
    };
    objects.push(format!("<< /Type /Catalog /Pages 2 0 R{catalog_extra} >>"));
    let kids: Vec<String> = (0..page_count)
        .map(|index| format!("{} 0 R", 3 + index * 2))
        .collect();
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {page_count} >>",
        kids.join(" ")
    ));
    for (index, text) in pages.iter().enumerate() {
        let page_id = 3 + index * 2;
        let content_id = page_id + 1;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 {font_id} 0 R >> >> /Contents {content_id} 0 R >>"
        ));
        let escaped = text.replace('(', "\\(").replace(')', "\\)");
        let content = format!("BT /F1 24 Tf 72 720 Td ({escaped}) Tj ET");
        objects.push(format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ));
    }
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned());
    if let Some(title) = outline_title {
        objects.push(format!(
            "<< /Type /Outlines /First {outline_item_id} 0 R /Last {outline_item_id} 0 R /Count 1 >>"
        ));
        objects.push(format!(
            "<< /Title ({title}) /Parent {outline_id} 0 R /Dest [3 0 R /Fit] >>"
        ));
    }
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
    }
    let xref_offset = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in &offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

/// Build the minimal XPS package fixture used by the XPS render test.
fn build_xps() -> Vec<u8> {
    let files: &[(&str, &str)] = &[
        (
            "[Content_Types].xml",
            r##"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="fdseq" ContentType="application/vnd.ms-package.xps-fixeddocumentsequence+xml"/>
<Default Extension="fdoc" ContentType="application/vnd.ms-package.xps-fixeddocument+xml"/>
<Default Extension="fpage" ContentType="application/vnd.ms-package.xps-fixedpage+xml"/>
</Types>"##,
        ),
        (
            "_rels/.rels",
            r##"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="R1" Type="http://schemas.microsoft.com/xps/2005/06/fixedrepresentation" Target="/FixedDocumentSequence.fdseq"/>
</Relationships>"##,
        ),
        (
            "FixedDocumentSequence.fdseq",
            r##"<?xml version="1.0" encoding="UTF-8"?>
<FixedDocumentSequence xmlns="http://schemas.microsoft.com/xps/2005/06">
<DocumentReference Source="/Documents/1/FixedDocument.fdoc"/>
</FixedDocumentSequence>"##,
        ),
        (
            "Documents/1/FixedDocument.fdoc",
            r##"<?xml version="1.0" encoding="UTF-8"?>
<FixedDocument xmlns="http://schemas.microsoft.com/xps/2005/06">
<PageContent Source="/Documents/1/Pages/1.fpage"/>
</FixedDocument>"##,
        ),
        (
            "Documents/1/_rels/FixedDocument.fdoc.rels",
            r##"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="R1" Type="http://schemas.microsoft.com/xps/2005/06/required-resource" Target="/Documents/1/Pages/1.fpage"/>
</Relationships>"##,
        ),
        (
            "Documents/1/Pages/1.fpage",
            r##"<?xml version="1.0" encoding="UTF-8"?>
<FixedPage xmlns="http://schemas.microsoft.com/xps/2005/06" Width="816" Height="1056" xml:lang="en-US">
<Path Fill="#FF00FF00" Data="M 100,100 L 300,100 300,300 100,300 Z"/>
</FixedPage>"##,
        ),
    ];
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, content) in files {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .expect("xps entry");
        writer.write_all(content.as_bytes()).expect("xps bytes");
    }
    writer.finish().expect("xps finish").into_inner()
}

#[tokio::test]
async fn pdf_inspect_render_cover_outline_and_text_boxes() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = write_fixture(
        &dir,
        "book.pdf",
        &build_pdf(&["Hello Luthesca", "Second page"], Some("Chapter One")),
    );
    let tiles = Arc::new(TileCache::with_default_budget());
    let adapter = MupdfAdapter::with_tile_cache(Arc::clone(&tiles)).expect("adapter");
    let work = adapter.inspect(&path).await.expect("inspect pdf");
    assert_eq!(work.format_id, "pdf");
    assert_eq!(work.pipeline, RenderPipeline::Pages);
    assert_eq!(work.page_count, 2);
    assert_eq!(work.toc.len(), 1);
    assert_eq!(work.toc[0].title, "Chapter One");
    assert_eq!(work.toc[0].chapter_idx, 1);
    assert!(work.cover.is_some_and(|cover| !cover.bytes.is_empty()));

    let record = WorkRecord::new("pdf-1", "pdf", RenderPipeline::Pages, &path);
    let page = adapter
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect("render page 0");
    assert_eq!(page.page_idx, 0);
    assert_eq!(page.page_count, 2);
    assert_eq!(page.mime, MIME_WEBP);
    assert!(page.width > 0 && page.height > 0);
    let decoded = image::load_from_memory(&page.bytes).expect("decode rendered page");
    assert_eq!(
        (decoded.width(), decoded.height()),
        (page.width, page.height)
    );
    assert!(
        tiles.resident_bytes() > 0,
        "shared tile cache received the render"
    );
    assert_eq!(adapter.tile_cache().len(), tiles.len());
    let cached = adapter
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect("cached page 0");
    assert_eq!(cached.page_count, 2, "cache hits keep the page count");
    assert_eq!(
        cached.bytes, page.bytes,
        "cache hits return identical bytes"
    );

    let png = adapter
        .read_page(
            &record,
            1,
            &AcceptCaps {
                webp: false,
                ..AcceptCaps::browser()
            },
        )
        .await
        .expect("render png page");
    assert_eq!(png.mime, MIME_PNG);
    assert!(png.bytes.starts_with(b"\x89PNG"));

    let half = adapter
        .render_page_at(&path, 0, 600, &AcceptCaps::browser())
        .await
        .expect("render at 600 px");
    assert!(
        (i64::from(half.height) - 600).abs() <= 2,
        "explicit long-edge target honoured: {}",
        half.height
    );
    assert!(
        half.width < page.width,
        "smaller density yields a smaller page"
    );

    let text = adapter.page_text_boxes(&path, 0).await.expect("text boxes");
    assert!(text.contains("Hello"), "{text}");
    assert!(text.contains("Luthesca"), "{text}");

    let range = adapter
        .read_page(&record, 9, &AcceptCaps::browser())
        .await
        .expect_err("page range");
    assert!(matches!(range, FormatError::PageOutOfRange { .. }));
}

#[tokio::test]
async fn xps_fixture_renders_first_page() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = write_fixture(&dir, "leaflet.xps", &build_xps());
    let adapter = MupdfAdapter::new().expect("adapter");
    let work = adapter.inspect(&path).await.expect("inspect xps");
    assert_eq!(work.format_id, "xps");
    assert_eq!(work.page_count, 1);
    let record = WorkRecord::new("xps-1", "xps", RenderPipeline::Pages, &path);
    let page = adapter
        .read_page(&record, 0, &AcceptCaps::browser())
        .await
        .expect("render xps");
    assert!(page.width > 0 && page.height > 0);
    image::load_from_memory(&page.bytes).expect("decode xps render");
}

#[tokio::test]
async fn invalid_pdf_returns_typed_error() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = write_fixture(&dir, "broken.pdf", b"%PDF-1.4\nnot a real pdf");
    let adapter = MupdfAdapter::new().expect("adapter");
    let error = adapter.inspect(&path).await.expect_err("invalid pdf");
    assert!(
        matches!(
            error,
            FormatError::InvalidData(_) | FormatError::Unsupported(_)
        ),
        "{error}"
    );
}

#[tokio::test]
async fn page_dimensions_probe_returns_media_boxes_without_rasterizing() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = write_fixture(&dir, "dimensions.pdf", &build_pdf(&["one", "two"], None));
    let tiles = Arc::new(TileCache::with_default_budget());
    let adapter = MupdfAdapter::with_tile_cache(Arc::clone(&tiles)).expect("adapter");
    let dims = adapter
        .page_dimensions(&path, 2)
        .await
        .expect("probe page dimensions");
    assert_eq!(dims, vec![(612, 792), (612, 792)]);
    assert_eq!(
        tiles.len(),
        0,
        "probing page boxes must not rasterize or cache any page"
    );

    // `page_count == 0` means "all pages"; an out-of-range cap is clamped.
    assert_eq!(
        adapter.page_dimensions(&path, 0).await.expect("all pages"),
        vec![(612, 792), (612, 792)]
    );
    assert_eq!(
        adapter.page_dimensions(&path, 9).await.expect("clamped"),
        vec![(612, 792), (612, 792)]
    );

    let broken = write_fixture(&dir, "broken-dims.pdf", b"%PDF-1.4\nnot a pdf");
    assert!(adapter.page_dimensions(&broken, 1).await.is_err());
}

#[tokio::test]
async fn pdf_without_info_title_uses_cleaned_filename_fallback() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let path = write_fixture(
        &dir,
        "Vinland Saga Vol.01 (2005) (Digital).pdf",
        &build_pdf(&["page"], None),
    );
    let adapter = MupdfAdapter::new().expect("adapter");
    let inspected = adapter.inspect(&path).await.expect("inspect pdf");
    assert_eq!(inspected.title, "Vinland Saga Vol.01");
    assert!(inspected.cover.is_some());
}
