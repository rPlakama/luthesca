//! `.mobi` / `.azw` / `.azw3` / `.kf8` reflowable adapter via the `mobi` crate.
//!
//! Unpacks the PalmDB/MOBI HTML stream, EXTH metadata (title, author, language,
//! cover offset), embedded cover images and splits the HTML into sanitized
//! chapters at `<h1>`–`<h3>` headings (threat T1 via [`super::markup`]).

use std::path::Path;

use mobi::Mobi;
use mobi::headers::ExthRecord;

use super::markup::{self, TextBook, clean_meta, make_chapter, sniff_image_media_type, text_error};
use super::{
    CoverImage, FormatAdapter, FormatResult, InspectedWork, RenderPipeline, SanitizedChapter,
    WorkRecord,
};

/// `works.format` id for Mobipocket books.
pub(crate) const FORMAT_MOBI: &str = "mobi";
/// `works.format` id for KF8 / AZW3 books.
pub(crate) const FORMAT_AZW3: &str = "azw3";

/// Cap on the whole MOBI container read into memory.
const MAX_MOBI_BYTES: u64 = 256 * 1024 * 1024;
/// Cap on the decoded MOBI text stream (heap-bomb guard, T2).
const MAX_MOBI_TEXT_BYTES: usize = 64 * 1024 * 1024;

fn language_tag(language: mobi::headers::Language) -> Option<&'static str> {
    use mobi::headers::Language;
    Some(match language {
        Language::English => "en",
        Language::French => "fr",
        Language::German => "de",
        Language::Spanish => "es",
        Language::Italian => "it",
        Language::Japanese => "ja",
        Language::Chinese => "zh",
        Language::Russian => "ru",
        Language::Portuguese => "pt",
        Language::Dutch => "nl",
        Language::Korean => "ko",
        Language::Polish => "pl",
        Language::Swedish => "sv",
        Language::Danish => "da",
        Language::Norwegian => "no",
        Language::Finnish => "fi",
        Language::Czech => "cs",
        Language::Turkish => "tr",
        Language::Greek => "el",
        Language::Hebrew => "he",
        Language::Hungarian => "hu",
        Language::Romanian => "ro",
        Language::Ukrainian => "uk",
        Language::Vietnamese => "vi",
        Language::Thai => "th",
        Language::Indonesian => "id",
        Language::Arabic => "ar",
        Language::Hindi => "hi",
        Language::Bengali => "bn",
        Language::Tamil => "ta",
        _ => return None,
    })
}

/// Reads an EXTH record holding a big-endian `u32`.
fn exth_u32(book: &Mobi, record: ExthRecord) -> Option<u32> {
    let bytes = book.metadata.exth_record(record)?.first()?;
    let array: [u8; 4] = bytes.get(..4)?.try_into().ok()?;
    Some(u32::from_be_bytes(array))
}

/// Extracts the EXTH-declared cover image (falling back to the first image).
fn extract_cover(book: &Mobi) -> Option<CoverImage> {
    let images = book.image_records();
    if images.is_empty() {
        return None;
    }
    let offset =
        exth_u32(book, ExthRecord::CoverOffset).or_else(|| exth_u32(book, ExthRecord::ThumbOffset));
    let record = offset
        .and_then(|offset| usize::try_from(offset).ok())
        .and_then(|offset| images.get(offset))
        .or_else(|| images.first())?;
    let mime = sniff_image_media_type(record.content)?;
    Some(CoverImage::new(record.content.to_vec(), mime))
}

/// Parses a MOBI-family container into the intermediate model.
pub(crate) fn parse_mobi_file(path: &Path, format_id: &'static str) -> FormatResult<TextBook> {
    let bytes = markup::read_file_capped(path, MAX_MOBI_BYTES)?;
    let book = Mobi::new(bytes)
        .map_err(|err| text_error(format_id, format!("cannot parse MOBI container: {err}")))?;
    // Bound the allocation before decoding: the PalmDOC header declares the
    // text length, so an absurd value is rejected without materializing it.
    let declared_text = usize::try_from(book.metadata.palmdoc.text_length).unwrap_or(usize::MAX);
    if declared_text > MAX_MOBI_TEXT_BYTES {
        return Err(text_error(
            format_id,
            format!(
                "declared MOBI text length {declared_text} exceeds the {MAX_MOBI_TEXT_BYTES}-byte text cap"
            ),
        ));
    }
    let content = book
        .content_as_string()
        .map_err(|err| text_error(format_id, format!("cannot decode MOBI text stream: {err}")))?;
    if content.trim().is_empty() {
        return Err(text_error(format_id, "MOBI container has no text content"));
    }
    if content.len() > MAX_MOBI_TEXT_BYTES {
        return Err(text_error(
            format_id,
            format!("decoded MOBI text exceeds the {MAX_MOBI_TEXT_BYTES}-byte text cap"),
        ));
    }
    let mut parsed = TextBook::new(format_id);
    parsed.title = clean_meta(&book.title());
    parsed.author = book.author().and_then(|author| clean_meta(&author));
    parsed.language = language_tag(book.language()).map(str::to_string);
    parsed.summary = book.description().and_then(|description| {
        let plain = markup::normalize_text(&markup::plain_text(&description));
        let capped: String = plain.chars().take(2000).collect();
        clean_meta(&capped)
    });
    parsed.cover = extract_cover(&book);
    let mut chapters = markup::html_chapters_from_source(&content).unwrap_or_default();
    if chapters.is_empty() {
        chapters.push(make_chapter(parsed.title.clone(), None, &content));
    }
    parsed.chapters = chapters;
    parsed.finalize()
}

/// Mobipocket (`.mobi`, `.azw`, `.kf8`) adapter.
#[derive(Debug, Default, Clone, Copy)]
pub struct MobiAdapter;

/// KF8 / AZW3 (`.azw3`) adapter.
#[derive(Debug, Default, Clone, Copy)]
pub struct Azw3Adapter;

#[async_trait::async_trait]
impl FormatAdapter for MobiAdapter {
    fn format_id(&self) -> &'static str {
        FORMAT_MOBI
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Text
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        markup::inspect_text(path, |path| parse_mobi_file(path, FORMAT_MOBI)).await
    }

    async fn read_chapter(
        &self,
        work: &WorkRecord,
        chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        markup::read_text_chapter(work, chapter_idx, |path| parse_mobi_file(path, FORMAT_MOBI))
            .await
    }
}

#[async_trait::async_trait]
impl FormatAdapter for Azw3Adapter {
    fn format_id(&self) -> &'static str {
        FORMAT_AZW3
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Text
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        markup::inspect_text(path, |path| parse_mobi_file(path, FORMAT_AZW3)).await
    }

    async fn read_chapter(
        &self,
        work: &WorkRecord,
        chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        markup::read_text_chapter(work, chapter_idx, |path| parse_mobi_file(path, FORMAT_AZW3))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const PNG: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, b'I', b'H', b'D', b'R', 0,
        0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0A, b'I', b'D',
        b'A', b'T', 0x78, 0x9C, 0x63, 0, 0, 0, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];

    fn push_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_be_bytes());
    }

    fn push_u16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_be_bytes());
    }

    fn exth_entry(kind: u32, data: &[u8]) -> Vec<u8> {
        let mut entry = Vec::with_capacity(8 + data.len());
        push_u32(&mut entry, kind);
        push_u32(
            &mut entry,
            u32::try_from(8 + data.len()).expect("exth record length"),
        );
        entry.extend_from_slice(data);
        entry
    }

    /// Builds a minimal uncompressed PalmDB/MOBI file: header record with
    /// EXTH metadata, one text record and one PNG cover record.
    fn minimal_mobi(content: &str) -> Vec<u8> {
        const NUM_RECORDS: usize = 3;
        let name = b"mobi_fixture";
        let title = b"MOBI Test";
        let author = b"Mobile Author";

        let mut exth_payload = Vec::new();
        exth_payload.extend(exth_entry(100, author)); // EXTH author
        exth_payload.extend(exth_entry(503, title)); // EXTH title
        exth_payload.extend(exth_entry(201, &0u32.to_be_bytes())); // cover offset
        let exth_total = u32::try_from(12 + exth_payload.len()).expect("exth length");
        let mut exth = Vec::new();
        exth.extend_from_slice(b"EXTH");
        push_u32(&mut exth, exth_total);
        push_u32(&mut exth, 3);
        exth.extend_from_slice(&exth_payload);

        // MOBI header (232 bytes incl. identifier + header_length).
        let mut mobi = Vec::with_capacity(232);
        mobi.extend_from_slice(b"MOBI");
        push_u32(&mut mobi, 232);
        push_u32(&mut mobi, 2); // MobiPocketBook
        push_u32(&mut mobi, 65_001); // UTF-8
        push_u32(&mut mobi, 0); // id
        push_u32(&mut mobi, 0); // gen version
        push_u32(&mut mobi, 0); // ortho index
        push_u32(&mut mobi, 0); // inflect index
        push_u32(&mut mobi, 0); // index names
        push_u32(&mut mobi, 0); // index keys
        for _ in 0..6 {
            push_u32(&mut mobi, 0); // extra indices
        }
        push_u32(&mut mobi, 3); // first_non_book_index
        let name_offset = 16 + 232 + u32::try_from(exth.len()).expect("exth len");
        push_u32(&mut mobi, name_offset);
        push_u32(&mut mobi, u32::try_from(name.len()).expect("name len"));
        push_u16(&mut mobi, 0); // unused
        mobi.push(0); // locale
        mobi.push(0); // language code
        push_u32(&mut mobi, 0); // input language
        push_u32(&mut mobi, 0); // output language
        push_u32(&mut mobi, 6); // format version
        push_u32(&mut mobi, 2); // first image index
        push_u32(&mut mobi, 0); // first huff record
        push_u32(&mut mobi, 0); // huff record count
        push_u32(&mut mobi, 0); // huff table offset
        push_u32(&mut mobi, 0); // huff table length
        push_u32(&mut mobi, 0x40); // EXTH present
        mobi.extend_from_slice(&[0u8; 32]); // unused_0
        push_u32(&mut mobi, 0xFFFF_FFFF); // unused_1
        push_u32(&mut mobi, 0); // drm offset
        push_u32(&mut mobi, 0); // drm count
        push_u32(&mut mobi, 0); // drm size
        push_u32(&mut mobi, 0); // drm flags
        mobi.extend_from_slice(&[0u8; 8]); // unused_2
        push_u16(&mut mobi, 1); // first content record
        push_u16(&mut mobi, 1); // last content record
        push_u32(&mut mobi, 1); // unused_3
        push_u32(&mut mobi, 0); // fcis record
        push_u32(&mut mobi, 1); // unused_4
        push_u32(&mut mobi, 0); // flis record
        push_u32(&mut mobi, 1); // unused_5
        mobi.extend_from_slice(&0u64.to_be_bytes()); // unused_6
        push_u32(&mut mobi, 0xFFFF_FFFF); // unused_7
        push_u32(&mut mobi, 0); // first compilation section count
        push_u32(&mut mobi, 0xFFFF_FFFF); // data section count
        push_u32(&mut mobi, 0xFFFF_FFFF); // unused_8
        push_u32(&mut mobi, 0); // extra record data flags
        push_u32(&mut mobi, 0xFFFF_FFFF); // first index record
        assert_eq!(mobi.len(), 232, "MOBI header must be 232 bytes");

        let mut palm_doc = Vec::with_capacity(16);
        push_u16(&mut palm_doc, 1); // compression: none
        push_u16(&mut palm_doc, 0);
        push_u32(
            &mut palm_doc,
            u32::try_from(content.len()).expect("content length"),
        );
        push_u16(&mut palm_doc, 1); // record count
        push_u16(&mut palm_doc, 4096); // record size
        push_u16(&mut palm_doc, 0); // encryption: none
        push_u16(&mut palm_doc, 0);
        assert_eq!(palm_doc.len(), 16, "PalmDOC header must be 16 bytes");

        let mut record0 = Vec::new();
        record0.extend_from_slice(&palm_doc);
        record0.extend_from_slice(&mobi);
        record0.extend_from_slice(&exth);
        record0.extend_from_slice(name);
        let text = content.as_bytes();
        // PalmDB header (78) + record table (8 * n) + the 2-byte record-list
        // terminator that `mobi` reads after the table.
        let record0_offset = 80 + 8 * NUM_RECORDS;
        let record1_offset = record0_offset + record0.len();
        let record2_offset = record1_offset + text.len();

        let mut out = Vec::with_capacity(record2_offset + PNG.len());
        let mut pdb_name = [0u8; 32];
        pdb_name[..name.len()].copy_from_slice(name);
        out.extend_from_slice(&pdb_name);
        push_u16(&mut out, 0); // attributes
        push_u16(&mut out, 0); // version
        push_u32(&mut out, 0); // created
        push_u32(&mut out, 0); // modified
        push_u32(&mut out, 0); // backup
        push_u32(&mut out, 0); // modnum
        push_u32(&mut out, 0); // app info
        push_u32(&mut out, 0); // sort info
        out.extend_from_slice(b"BOOK");
        out.extend_from_slice(b"MOBI");
        push_u32(&mut out, 1); // unique id seed
        push_u32(&mut out, 0); // next record list
        push_u16(&mut out, u16::try_from(NUM_RECORDS).expect("record count"));
        assert_eq!(out.len(), 78, "PalmDB header must be 78 bytes");
        let offsets = [record0_offset, record1_offset, record2_offset];
        for (id, offset) in offsets.iter().enumerate() {
            push_u32(&mut out, u32::try_from(*offset).expect("record offset"));
            push_u32(&mut out, u32::try_from(id).expect("record id"));
        }
        push_u16(&mut out, 0); // record-list terminator / extra bytes
        assert_eq!(
            out.len(),
            record0_offset,
            "record 0 must start after the terminator"
        );
        out.extend_from_slice(&record0);
        out.extend_from_slice(text);
        out.extend_from_slice(PNG);
        assert_eq!(out.len(), record2_offset + PNG.len());
        out
    }

    fn fixture_content() -> &'static str {
        "<html><body><h1>MOBI One</h1><p>First paragraph.</p>\
         <h2>MOBI Two</h2><p>Second <script>alert(1)</script> paragraph \
         <a href=\"javascript:alert(2)\">bad</a>.</p></body></html>"
    }

    fn temp_mobi(name: &str, bytes: &[u8]) -> tempfile::NamedTempFile {
        let mut file = tempfile::Builder::new()
            .suffix(name)
            .tempfile()
            .expect("temp mobi");
        file.write_all(bytes).expect("write fixture");
        file
    }

    #[test]
    fn mobi_container_parses_metadata_cover_and_chapters() {
        let bytes = minimal_mobi(fixture_content());
        let book = parse_mobi_file_bytes(&bytes, FORMAT_MOBI).expect("parse mobi");
        assert_eq!(book.format_id, "mobi");
        assert_eq!(book.title.as_deref(), Some("MOBI Test"));
        assert_eq!(book.author.as_deref(), Some("Mobile Author"));
        let cover = book.cover.as_ref().expect("cover");
        assert_eq!(cover.mime, "image/png");
        assert_eq!(book.chapters.len(), 2);
        assert_eq!(book.chapters[0].title.as_deref(), Some("MOBI One"));
        assert_eq!(book.chapters[1].title.as_deref(), Some("MOBI Two"));
        let joined = format!("{}{}", book.chapters[0].html, book.chapters[1].html);
        assert!(!joined.contains("<script"));
        assert!(!joined.contains("javascript:"));
        assert!(joined.contains("First paragraph."));
    }

    /// Test helper: same as [`parse_mobi_file`] but from bytes.
    fn parse_mobi_file_bytes(bytes: &[u8], format_id: &'static str) -> FormatResult<TextBook> {
        let file = temp_mobi(".mobi", bytes);
        parse_mobi_file(file.path(), format_id)
    }

    #[test]
    fn azw3_adapter_reports_azw3_format_id() {
        let file = temp_mobi(".azw3", &minimal_mobi(fixture_content()));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let inspected = runtime
            .block_on(Azw3Adapter.inspect(file.path()))
            .expect("inspect azw3");
        assert_eq!(inspected.format_id, "azw3");
        assert_eq!(inspected.chapter_count, 2);
        let work = WorkRecord::new("w", "azw3", RenderPipeline::Text, file.path());
        let chapter = runtime
            .block_on(Azw3Adapter.read_chapter(&work, 1))
            .expect("chapter");
        assert_eq!(chapter.title, "MOBI One");
    }

    #[test]
    fn mobi_adapter_inspect_and_range_errors() {
        let file = temp_mobi(".mobi", &minimal_mobi(fixture_content()));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let inspected = runtime
            .block_on(MobiAdapter.inspect(file.path()))
            .expect("inspect mobi");
        assert_eq!(inspected.format_id, "mobi");
        let work = WorkRecord::new("w", "mobi", RenderPipeline::Text, file.path());
        assert!(matches!(
            runtime.block_on(MobiAdapter.read_chapter(&work, 99)),
            Err(crate::formats::FormatError::ChapterOutOfRange { .. })
        ));
    }

    #[test]
    fn declared_text_length_over_cap_is_rejected_before_decode() {
        let mut bytes = minimal_mobi(fixture_content());
        // Record 0 starts after the PalmDB header/table/terminator; its PalmDOC
        // header puts text_length at offset +4 from the record start.
        let text_length_offset = 80 + 8 * 3 + 4;
        let declared = u32::try_from(MAX_MOBI_TEXT_BYTES + 1).expect("cap fits u32");
        bytes[text_length_offset..text_length_offset + 4].copy_from_slice(&declared.to_be_bytes());
        let file = temp_mobi(".mobi", &bytes);
        match parse_mobi_file(file.path(), FORMAT_MOBI) {
            Err(error) => assert!(
                error.to_string().contains("declared MOBI text length"),
                "unexpected error: {error}"
            ),
            Ok(_) => panic!("oversized declared MOBI text length must be rejected"),
        }
    }

    #[test]
    fn mobi_rejects_garbage() {
        let file = temp_mobi(".mobi", b"not a mobi file at all");
        assert!(parse_mobi_file(file.path(), FORMAT_MOBI).is_err());
    }
}
