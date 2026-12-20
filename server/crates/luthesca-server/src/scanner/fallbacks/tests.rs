//! Unit tests for the §5.1 folder-series and §5.2 filename-order fallbacks.
//!
//! Every worked example from `docs/moontier/expected-metadata.md` §5.1/§5.2 is
//! pinned here, plus the negative cases (books, `[Caps.]` ranges, release tags,
//! unbalanced brackets) the scanner must not invent metadata for.

use std::path::Path;

use super::{
    SeriesInput, SeriesOrderKind, clean_folder_series, filename_series_order, folder_component,
    folder_majority_series, folder_series, resolve_series_order, resolve_series_titles,
};

#[test]
fn cleans_every_documented_folder_example() {
    // expected-metadata.md §5.1 table, in order.
    let cases = [
        (
            "Blood on the Tracks (2020-2024) (Digital) (LuCaZ)",
            "Blood on the Tracks",
        ),
        ("The Boxer (Digital) (YameteOnii-sama)", "The Boxer"),
        (
            "JoJo no Kimyou na Bouken Part 8_ JoJolion",
            "JoJo no Kimyou na Bouken Part 8: JoJolion",
        ),
        (
            "Kenki Renka_ Re_Zero kara Hajimeru Isekai Seikatsu † Shinmeitan",
            "Kenki Renka: Re:Zero kara Hajimeru Isekai Seikatsu † Shinmeitan",
        ),
        // §5.1: metadata majority supplies the expected title; the cleaned
        // folder name is the fallback spelling and must keep its `: ` form.
        (
            "Mushoku Tensei_ Jobless Reincarnation (LN) - [Completo] _ Traduzido por Tsundoku Traduções",
            "Mushoku Tensei: Jobless Reincarnation",
        ),
        ("Overlord (LN) - [Completo] _ Traduzido por PH", "Overlord"),
        ("Aportecaria", "Aportecaria"),
        ("Golden Kamuy (2014)", "Golden Kamuy"),
        ("Vagabond (1998)", "Vagabond"),
        ("Vinland Saga (2005)", "Vinland Saga"),
        // Folders that need no cleaning keep their spelling verbatim.
        ("Centuria", "Centuria"),
        ("Hells Paradise", "Hells Paradise"),
        ("RE: Zero", "RE: Zero"),
        ("Re:Zero Ex", "Re:Zero Ex"),
        ("Trigun Maximum", "Trigun Maximum"),
        ("Swordmaster’s Youngest Son", "Swordmaster’s Youngest Son"),
        // Unicode trailing separators are part of the trim set.
        ("  - Vagabond – — : . , _ ", "Vagabond"),
        // Unbalanced brackets must not panic; the unclosed group is dropped.
        (
            "Sentenced to Be a Hero [Yen Press",
            "Sentenced to Be a Hero",
        ),
        ("Series (Digital", "Series"),
    ];
    for (raw, expected) in cases {
        assert_eq!(
            clean_folder_series(raw).as_deref(),
            Some(expected),
            "raw folder {raw:?}"
        );
    }
}

#[test]
fn cleans_empty_folder_names_to_none() {
    for raw in ["", "   ", "[]", "()", "-", ": . , _", "[Completo]"] {
        assert_eq!(clean_folder_series(raw), None, "raw folder {raw:?}");
    }
}

#[test]
fn underscore_conventions_become_colons() {
    // §5.1: `X_ Y` → `X: Y` and remaining `_` → `:` (equivalent to a replace).
    assert_eq!(
        clean_folder_series("JoJo no Kimyou na Bouken Part 8_ JoJolion").as_deref(),
        Some("JoJo no Kimyou na Bouken Part 8: JoJolion")
    );
    assert_eq!(
        clean_folder_series("Re_Zero kara Hajimeru Isekai Seikatsu").as_deref(),
        Some("Re:Zero kara Hajimeru Isekai Seikatsu")
    );
    assert_eq!(
        clean_folder_series("Trailing_").as_deref(),
        Some("Trailing")
    );
}

#[test]
fn folder_component_is_the_first_component_below_the_root() {
    let root = Path::new("/library/mangas");
    assert_eq!(
        folder_component(Path::new("/library/mangas/Series (2020)/Vol. 01.cbz"), root).as_deref(),
        Some("Series (2020)")
    );
    // Nested subfolders are ignored: the first component is the series folder.
    assert_eq!(
        folder_component(Path::new("/library/mangas/Series/EPUB/Volume 1.epub"), root).as_deref(),
        Some("Series")
    );
    // Files directly in the root never invent a series.
    assert_eq!(
        folder_component(Path::new("/library/mangas/Vol. 01.cbz"), root),
        None
    );
    // Paths outside the root are rejected.
    assert_eq!(
        folder_component(Path::new("/other/Series/Vol. 01.cbz"), root),
        None
    );
}

#[test]
fn folder_series_only_applies_to_manga_and_novel() {
    let root = Path::new("/library/novels");
    let path = Path::new("/library/novels/Re:Zero Ex/EPUB/Volume 1.epub");
    assert_eq!(
        folder_series(path, root, "novel").as_deref(),
        Some("Re:Zero Ex")
    );
    assert_eq!(
        folder_series(path, root, "manga").as_deref(),
        Some("Re:Zero Ex")
    );
    // Books and articles are standalone: no invented series.
    assert_eq!(folder_series(path, root, "book"), None);
    assert_eq!(folder_series(path, root, "article"), None);
    // A file directly in the root has no series folder.
    assert_eq!(
        folder_series(Path::new("/library/novels/Standalone.epub"), root, "novel"),
        None
    );
}

#[test]
fn folder_majority_needs_sixty_percent_of_the_folder_works() {
    // 10/10 declared the same series.
    let all = [Some("Tokyo Ghoul")];
    assert_eq!(folder_majority_series(&all).as_deref(), Some("Tokyo Ghoul"));

    // 6/10 = 60 % (inclusive threshold).
    let sixty = [
        Some("Sui Ishida"),
        Some("Sui Ishida"),
        Some("Sui Ishida"),
        Some("Sui Ishida"),
        Some("Sui Ishida"),
        Some("Sui Ishida"),
        None,
        None,
        None,
        None,
    ];
    assert_eq!(
        folder_majority_series(&sixty).as_deref(),
        Some("Sui Ishida")
    );

    // 5/10 = 50 % is not a majority: the caller falls back to the folder name.
    let fifty = [
        Some("Sui Ishida"),
        Some("Sui Ishida"),
        Some("Sui Ishida"),
        Some("Sui Ishida"),
        Some("Sui Ishida"),
        None,
        None,
        None,
        None,
        None,
    ];
    assert_eq!(folder_majority_series(&fifty), None);

    // A different series in the minority never wins.
    let split = [Some("A"), Some("A"), Some("A"), Some("B")];
    assert_eq!(folder_majority_series(&split).as_deref(), Some("A"));
    assert_eq!(folder_majority_series(&[Some("A"), Some("B")]), None);
    assert_eq!(folder_majority_series(&[]), None);
    assert_eq!(folder_majority_series(&[None, None]), None);
    // Blank declarations are ignored and count as undeclared.
    assert_eq!(folder_majority_series(&[Some(" "), None, Some("X")]), None);
}

#[test]
fn folder_majority_is_case_and_punctuation_insensitive_and_keeps_a_spelling() {
    // `Konosuba: … World!` vs `… World` normalize to the same series; the most
    // common raw spelling wins, ties fall back to the lexicographically first.
    let conv = [
        Some("Konosuba: God's Blessing on This Wonderful World!"),
        Some("Konosuba: God's Blessing on This Wonderful World!"),
        Some("Konosuba: God's Blessing on This Wonderful World"),
    ];
    assert_eq!(
        folder_majority_series(&conv).as_deref(),
        Some("Konosuba: God's Blessing on This Wonderful World!")
    );
    let tie = [Some("Re:Zero Ex"), Some("RE: Zero Ex")];
    assert_eq!(folder_majority_series(&tie).as_deref(), Some("RE: Zero Ex"));
}

#[test]
fn resolve_series_titles_metadata_wins_and_folder_majority_fills_gaps() {
    let mangas = Path::new("/library/mangas");
    let novels = Path::new("/library/novels");
    let books = Path::new("/library/books");
    let other_novels = Path::new("/library/novels-b");
    let declared_folder = mangas.join("Folder (2020)/Vol. 01.cbz");
    let fallback_folder = mangas.join("Folder (2020)/Vol. 02.cbz");
    let mixed_declared_a = novels.join("Mixed Release/Vol. 01.epub");
    let mixed_declared_b = novels.join("Mixed Release/Vol. 02.epub");
    let mixed_fallback = novels.join("Mixed Release/Vol. 03.epub");
    let book = books.join("local/Standalone.epub");
    let declared_book = books.join("local/Collected.epub");
    let root_file = mangas.join("Vol. 01.cbz");
    let other_library = other_novels.join("Mixed Release/Vol. 01.epub");
    let inputs = [
        // Declared metadata is preserved verbatim, even against the folder name.
        SeriesInput {
            library_id: "mangas",
            path: &declared_folder,
            library_root: mangas,
            media_type: "manga",
            declared: Some("Declared Series"),
        },
        // Undeclared work in a folder without a declared majority → cleaned
        // folder name.
        SeriesInput {
            library_id: "mangas",
            path: &fallback_folder,
            library_root: mangas,
            media_type: "manga",
            declared: None,
        },
        // Undeclared work in a folder with a 2/3 declared majority → majority
        // spelling (so the folder never splits across two series rows).
        SeriesInput {
            library_id: "novels",
            path: &mixed_declared_a,
            library_root: novels,
            media_type: "novel",
            declared: Some("Canonical"),
        },
        SeriesInput {
            library_id: "novels",
            path: &mixed_declared_b,
            library_root: novels,
            media_type: "novel",
            declared: Some("Canonical"),
        },
        SeriesInput {
            library_id: "novels",
            path: &mixed_fallback,
            library_root: novels,
            media_type: "novel",
            declared: None,
        },
        // Books/articles never get an invented series…
        SeriesInput {
            library_id: "books",
            path: &book,
            library_root: books,
            media_type: "book",
            declared: None,
        },
        // …but declared book metadata is still honored.
        SeriesInput {
            library_id: "books",
            path: &declared_book,
            library_root: books,
            media_type: "book",
            declared: Some("Book Collection"),
        },
        // Root-level files never invent a series.
        SeriesInput {
            library_id: "mangas",
            path: &root_file,
            library_root: mangas,
            media_type: "manga",
            declared: None,
        },
        // The same folder spelling in two libraries is scoped separately.
        SeriesInput {
            library_id: "novels-b",
            path: &other_library,
            library_root: other_novels,
            media_type: "novel",
            declared: None,
        },
    ];
    let titles = resolve_series_titles(&inputs);
    assert_eq!(
        titles,
        vec![
            Some("Declared Series".to_owned()),
            Some("Folder".to_owned()),
            Some("Canonical".to_owned()),
            Some("Canonical".to_owned()),
            Some("Canonical".to_owned()),
            None,
            Some("Book Collection".to_owned()),
            None,
            Some("Mixed Release".to_owned()),
        ]
    );
}

#[test]
fn filename_order_parses_every_documented_example() {
    let cases = [
        ("Vinland Saga Vol.01.pdf", 1.0, SeriesOrderKind::Volume),
        (
            "Trigun Maximum - Volume 01 .cbr",
            1.0,
            SeriesOrderKind::Volume,
        ),
        ("Vol. 21 [Caps. 180-188].cbz", 21.0, SeriesOrderKind::Volume),
        (
            "Vol. 100 [Caps. 077 - 080].cbr",
            100.0,
            SeriesOrderKind::Volume,
        ),
        (
            "Blood on the Tracks v01 (2020) (Digital) (LuCaZ).cbz",
            1.0,
            SeriesOrderKind::Volume,
        ),
        (
            "ReZero - v01 (Web Novel Edition).epub",
            1.0,
            SeriesOrderKind::Volume,
        ),
        ("Chapter 001.cbz", 1.0, SeriesOrderKind::Chapter),
        ("Capítulo 76", 76.0, SeriesOrderKind::Chapter),
        ("unofficial_Ch. 13.5", 13.5, SeriesOrderKind::Chapter),
        ("Ch. 20.5.cbz", 20.5, SeriesOrderKind::Chapter),
        (
            "The Boxer 001 (2020) (Digital) (YameteOnii-sama).cbz",
            1.0,
            SeriesOrderKind::Chapter,
        ),
        (
            "The Boxer 122_1 (2020) (Digital) (YameteOnii-sama).cbz",
            122.1,
            SeriesOrderKind::Chapter,
        ),
        ("The Boxer 093_4.cbz", 93.4, SeriesOrderKind::Chapter),
        (
            "Tokyo Ghoul - Capítulo 48.5 [ShadowCam].cbz",
            48.5,
            SeriesOrderKind::Chapter,
        ),
        (
            "The Beginning After The End - Volume 8_5.epub",
            8.5,
            SeriesOrderKind::Volume,
        ),
        (
            "JoJolion - Vol. 01 [Caps. 001 - 005].cbr",
            1.0,
            SeriesOrderKind::Volume,
        ),
        (
            "Vol. 105 [Caps. 001 - 005].cbr",
            105.0,
            SeriesOrderKind::Volume,
        ),
        // Case-insensitive markers, adjacent separators and missing dots.
        ("VOL. 7.CBZ", 7.0, SeriesOrderKind::Volume),
        ("Series-v01.cbz", 1.0, SeriesOrderKind::Volume),
        ("Volume 03.cbr", 3.0, SeriesOrderKind::Volume),
        ("Vol 12.cbz", 12.0, SeriesOrderKind::Volume),
        ("Ch.7.cbz", 7.0, SeriesOrderKind::Chapter),
        ("cap. 9.cbz", 9.0, SeriesOrderKind::Chapter),
        // Decimals keep their place value.
        ("Volume 1.5.cbz", 1.5, SeriesOrderKind::Volume),
        // Leading scanlation-style chapter markers outrank embedded volumes.
        (
            "c003.1 - Volume 1 Extras.cbz",
            3.1,
            SeriesOrderKind::Chapter,
        ),
        ("c001: Dreams of Sound.cbz", 1.0, SeriesOrderKind::Chapter),
        ("c019.1 - Vol. 1.cbz", 19.1, SeriesOrderKind::Chapter),
        (
            "c017 Chapter 17 - Volume 6 {f}.cbz",
            17.0,
            SeriesOrderKind::Chapter,
        ),
    ];
    for (filename, order, kind) in cases {
        assert_eq!(
            filename_series_order(filename),
            Some((order, kind)),
            "filename {filename:?}"
        );
    }
}

#[test]
fn filename_order_never_uses_caps_ranges_or_invents_numbers() {
    let cases: [(&str, Option<f64>); 13] = [
        // §5.2: `[Caps. A-B]` ranges are evidence only and never an order.
        ("JoJolion [Caps. 001 - 005].cbr", None),
        ("JoJolion [Caps. 100-104].cbr", None),
        ("[Caps. 001-010].cbz", None),
        // Single-work novels/books/articles have no volume notion.
        ("HighQualitySoftwareEnginnering.pdf", None),
        ("Shadow Slave.epub", None),
        ("The Beginning After The End.epub", None),
        ("War and Peace.txt", None),
        ("Vagabond (1998).cbz", None),
        // Keywords without a number do not invent one.
        ("Volume.cbz", None),
        ("Chapter.cbz", None),
        ("Ch. Special.cbz", None),
        ("Volume One.cbz", None),
        // `c` followed by digits inside a word is not a chapter marker.
        ("C3PO.cbz", None),
    ];
    for (filename, expected) in cases {
        assert_eq!(
            filename_series_order(filename)
                .as_ref()
                .map(|(order, _)| *order),
            expected,
            "filename {filename:?}"
        );
    }
}

#[test]
fn filename_order_is_first_match_wins_in_table_order() {
    // Volume prefixes are authoritative over chapter numbers and ranges.
    assert_eq!(
        filename_series_order("Vol. 21 [Caps. 180-188].cbz"),
        Some((21.0, SeriesOrderKind::Volume))
    );
    // The `vNN` rule is evaluated before the chapter rule (§5.2 table order).
    assert_eq!(
        filename_series_order("Chapter 3 v05.cbz"),
        Some((5.0, SeriesOrderKind::Volume))
    );
    // `vol`/`volume` is evaluated before `vNN`.
    assert_eq!(
        filename_series_order("Volume 01 v02.cbz"),
        Some((1.0, SeriesOrderKind::Volume))
    );
}

#[test]
fn filename_order_strips_only_known_media_extensions() {
    // A known extension is stripped before parsing (`…01 .cbr` keeps a space).
    assert_eq!(
        filename_series_order("Trigun Maximum - Volume 01 .cbr").map(|(order, _)| order),
        Some(1.0)
    );
    // No extension: the decimal `13.5` must not be mistaken for a file suffix.
    assert_eq!(
        filename_series_order("unofficial_Ch. 13.5").map(|(order, _)| order),
        Some(13.5)
    );
    // A full path is accepted; the final component is parsed.
    assert_eq!(
        filename_series_order("/library/mangas/Series/Vol. 04.cbz").map(|(order, _)| order),
        Some(4.0)
    );
}

#[test]
fn series_order_precedence_prefers_metadata_then_filename_for_series_works() {
    // Container metadata wins over the filename fallback.
    assert_eq!(
        resolve_series_order("manga", Some(7.0), true, "Chapter 003.cbz", ""),
        Some(7.0)
    );
    // Filename fallback only for manga/novel works that belong to a series.
    assert_eq!(
        resolve_series_order("manga", None, true, "Chapter 007.cbz", ""),
        Some(7.0)
    );
    assert_eq!(
        resolve_series_order("novel", None, true, "Volume 3.epub", ""),
        Some(3.0)
    );
    assert_eq!(
        resolve_series_order("manga", None, false, "Chapter 007.cbz", ""),
        None
    );
    // Books never get an invented order…
    assert_eq!(
        resolve_series_order("book", None, true, "Volume 3.epub", ""),
        None
    );
    // …but a declared order survives even without a series (legacy behaviour).
    assert_eq!(
        resolve_series_order("book", Some(2.5), false, "Volume 3.epub", ""),
        Some(2.5)
    );
    // No filename number → no order.
    assert_eq!(
        resolve_series_order("novel", None, true, "Standalone.epub", ""),
        None
    );
}

#[test]
fn explicit_c_chapter_markers_outrank_embedded_volume_metadata() {
    // The adapter collapses ComicInfo Volume into `declared`; the leading
    // `cNNN.M` chapter marker in the title or filename is the better order.
    assert_eq!(
        resolve_series_order(
            "manga",
            Some(1.0),
            true,
            "Volume 1 Extras.cbz",
            "c003.1: Volume 1 Extras",
        ),
        Some(3.1)
    );
    assert_eq!(
        resolve_series_order(
            "manga",
            Some(6.0),
            true,
            "Chapter 17 - Volume 6 {f}.cbz",
            "c017: Chapter 17 - Volume 6 {f}",
        ),
        Some(17.0)
    );
    assert_eq!(
        resolve_series_order(
            "manga",
            Some(1.0),
            true,
            "c019.1 - Vol. 1.cbz",
            "c019.1: Vol. 1",
        ),
        Some(19.1)
    );
    assert_eq!(
        resolve_series_order("manga", None, true, "c001.cbz", "c001: Dreams of Sound"),
        Some(1.0)
    );
    // The override only applies to series works; books keep declared metadata.
    assert_eq!(
        resolve_series_order("book", Some(2.5), false, "c003.1.cbz", "c003.1: Extra"),
        Some(2.5)
    );
}
