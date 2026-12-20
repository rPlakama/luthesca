//! Synthetic library files for the real-server E2E suite (EPUB/CBZ/TXT/PDF).
//!
//! Everything here is generated at test time inside a `tempfile` root; no
//! binary fixtures are checked in. The generated catalog mirrors the T4.3
//! browser fixture data closely enough that a real server can satisfy the same
//! shell contract (titles for search, chapter counts for the reader, covers for
//! palette extraction, a 2-page CBZ for the manga reader and a literal
//! `/pages/` chapter body for the F2 text-cache policy probe).

#![allow(dead_code, reason = "shared E2E harness helpers")]

use std::fs;
use std::io::Write as _;
use std::path::Path;

use image::ImageEncoder;

/// One chapter written into a synthetic EPUB.
pub struct ChapterSpec<'a> {
    pub title: &'a str,
    pub body: &'a str,
}

/// Encodes a solid-colour RGBA PNG.
pub fn png(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            // A subtle gradient keeps the palette engine away from degenerate
            // single-pixel samples while staying deterministic.
            let shade = (x % 16 / 2 + y % 16 / 2) as u8;
            pixels.extend_from_slice(&[
                rgb[0].saturating_add(shade),
                rgb[1].saturating_add(shade),
                rgb[2].saturating_add(shade),
                255,
            ]);
        }
    }
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(&pixels, width, height, image::ExtendedColorType::Rgba8)
        .expect("encode fixture PNG");
    bytes
}

/// Writes a two-page `.cbz` comic archive at `path`.
pub fn write_cbz(path: &Path, pages: [[u8; 3]; 2]) {
    let file = fs::File::create(path).expect("create cbz");
    let mut writer = zip::ZipWriter::new(file);
    for (index, rgb) in pages.into_iter().enumerate() {
        let name = format!("{:03}.png", index + 1);
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .expect("start cbz page");
        writer.write_all(&png(48, 72, rgb)).expect("write cbz page");
    }
    writer.finish().expect("finish cbz");
}

/// Writes a minimal, valid reflowable EPUB 3 with an embedded PNG cover.
pub fn write_epub(
    path: &Path,
    title: &str,
    author: &str,
    summary: &str,
    chapters: &[ChapterSpec<'_>],
    cover_rgb: [u8; 3],
) {
    let file = fs::File::create(path).expect("create epub");
    let mut writer = zip::ZipWriter::new(file);
    let options = || {
        zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
    };

    let container = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">\n\
         <rootfiles><rootfile full-path=\"content.opf\" \
         media-type=\"application/oebps-package+xml\"/></rootfiles></container>\n",
    );
    let mut manifest = String::new();
    let mut spine = String::new();
    let mut nav_items = String::new();
    for (index, chapter) in chapters.iter().enumerate() {
        let number = index + 1;
        let href = format!("chapter{number}.xhtml");
        manifest.push_str(&format!(
            "  <item id=\"ch{number}\" href=\"{href}\" media-type=\"application/xhtml+xml\"/>\n"
        ));
        spine.push_str(&format!("  <itemref idref=\"ch{number}\"/>\n"));
        nav_items.push_str(&format!(
            "      <li><a href=\"{href}\">{}</a></li>\n",
            xml_escape(chapter.title)
        ));
        let page = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE html>\n\
             <html xmlns=\"http://www.w3.org/1999/xhtml\"><head>\
             <title>{}</title></head><body><h2>{}</h2>{}</body></html>\n",
            xml_escape(chapter.title),
            xml_escape(chapter.title),
            chapter.body,
        );
        writer.start_file(href, options()).expect("start chapter");
        writer.write_all(page.as_bytes()).expect("write chapter");
    }
    let opf = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" \
         unique-identifier=\"uid\">\n\
         <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n\
           <dc:identifier id=\"uid\">urn:uuid:luthesca-e2e-{}</dc:identifier>\n\
           <dc:title>{}</dc:title>\n\
           <dc:creator>{}</dc:creator>\n\
           <dc:language>en</dc:language>\n\
           <dc:description>{}</dc:description>\n\
           <meta property=\"dcterms:modified\">2024-01-01T00:00:00Z</meta>\n\
         </metadata>\n\
         <manifest>\n\
           <item id=\"cover-img\" href=\"cover.png\" media-type=\"image/png\" \
         properties=\"cover-image\"/>\n\
           <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" \
         properties=\"nav\"/>\n\
         {manifest}  </manifest>\n\
         <spine>\n{spine}  </spine>\n\
         </package>\n",
        xml_escape(&slug(title)),
        xml_escape(title),
        xml_escape(author),
        xml_escape(summary),
    );
    let nav = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <html xmlns=\"http://www.w3.org/1999/xhtml\" \
         xmlns:epub=\"http://www.idpf.org/2007/ops\"><head><title>Contents</title>\
         </head><body><nav epub:type=\"toc\"><ol>\n{nav_items}    </ol></nav></body></html>\n"
    );

    for (name, body) in [
        ("META-INF/container.xml", container.as_str()),
        ("content.opf", opf.as_str()),
        ("nav.xhtml", nav.as_str()),
    ] {
        writer
            .start_file(name, options())
            .expect("start epub entry");
        writer.write_all(body.as_bytes()).expect("write epub entry");
    }
    writer
        .start_file("cover.png", options())
        .expect("start cover");
    writer
        .write_all(&png(48, 72, cover_rgb))
        .expect("write cover");
    writer.finish().expect("finish epub");
}

/// Writes a metadata-headed, multi-chapter plain-text novel.
pub fn write_txt(path: &Path, title: &str, author: &str) {
    // Three long chapters so the real-browser phase can exercise continuous
    // scroll, content-anchored resume and paginated mode against the real
    // server (the short EPUB fixtures intentionally stay tiny policy cases).
    let mut body = format!("Title: {title}\nAuthor: {author}\n\n");
    for chapter in 1..=3 {
        body.push_str(&format!("Chapter {chapter}\n\n"));
        for paragraph in 0..50 {
            body.push_str(&format!(
                "Paragraph {paragraph} of chapter {chapter}. The lighthouse keeper counted the lanterns \
                 one by one while salt wind pressed against the glass and the harbour bell marked the \
                 hours. Logbook entries, weather notes and the quiet arithmetic of the tide filled the \
                 margins of every page until the keeper finally closed the book.\n\n"
            ));
        }
        if chapter == 1 {
            body.push_str("<script>alert(\"e2e\")</script>\n\n");
        }
    }
    body.push_str("A final entry closed the season.\n");
    fs::write(path, body).expect("write txt fixture");
}

/// Writes a minimal one-page PDF (Helvetica) that MuPDF can open without repair.
pub fn write_pdf(path: &Path) {
    let content: &[u8] = b"BT /F1 12 Tf 20 50 Td (Hello Luthesca) Tj ET";
    let mut content_object = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    content_object.extend_from_slice(content);
    content_object.extend_from_slice(b"\nendstream");
    let objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R \
           /Resources << /Font << /F1 5 0 R >> >> >>"
            .to_vec(),
        content_object,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ];
    let mut pdf: Vec<u8> = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets = Vec::with_capacity(objects.len());
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        pdf.extend_from_slice(object);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref_offset = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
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
    fs::write(path, pdf).expect("write pdf fixture");
}

/// Escapes text for XML attributes/character data.
fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// ASCII-only identifier fragment for the synthetic EPUB UID.
fn slug(raw: &str) -> String {
    raw.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}
