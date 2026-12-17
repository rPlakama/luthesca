//! Unit tests for structured series ordering and canonical sort keys.

use super::*;

fn input<'a>(
    title: &'a str,
    filename: &'a str,
    declared_number: Option<f64>,
    declared_volume: Option<f64>,
) -> SeriesOrderInput<'a> {
    SeriesOrderInput {
        media_type: "manga",
        has_series: true,
        title,
        filename,
        declared_number,
        declared_volume,
        declared_source: SeriesOrderSource::Metadata,
    }
}

#[test]
fn chapter_extras_stay_after_their_chapter_and_before_the_next() {
    let c001 = resolve_series_order(&input("c001: Dreams of Sound", "c001.cbz", None, None));
    let c003 = resolve_series_order(&input("c003: March", "c003.cbz", None, None));
    let extra = resolve_series_order(&input(
        "c003.1: Volume 1 Extras",
        "Volume 1 Extras.cbz",
        None,
        Some(1.0),
    ));
    let c004 = resolve_series_order(&input("c004: Next", "c004.cbz", None, None));
    assert_eq!(c001.order, Some(1.0));
    assert_eq!(c003.order, Some(3.0));
    assert_eq!(extra.order, Some(3.1));
    assert_eq!(extra.chapter, Some(3.1));
    assert_eq!(extra.volume, Some(1.0));
    assert_eq!(extra.sub, Some(0.1));
    assert_eq!(extra.kind, SeriesOrderKind::Extra);
    assert_eq!(c004.order, Some(4.0));
    let mut keys = vec![
        &c001.sort_key,
        &c003.sort_key,
        &extra.sort_key,
        &c004.sort_key,
    ];
    keys.sort();
    assert_eq!(
        keys,
        vec![
            &c001.sort_key,
            &c003.sort_key,
            &extra.sort_key,
            &c004.sort_key
        ]
    );
}

#[test]
fn explicit_chapter_markers_keep_volume_evidence_but_win_primary() {
    let resolved = resolve_series_order(&input(
        "c017: Chapter 17 - Volume 6",
        "Chapter 17 - Volume 6.cbz",
        Some(6.0),
        Some(6.0),
    ));
    assert_eq!(resolved.order, Some(17.0));
    assert_eq!(resolved.chapter, Some(17.0));
    assert_eq!(resolved.volume, Some(6.0));
    assert_eq!(resolved.kind, SeriesOrderKind::Chapter);
    assert_eq!(resolved.source, Some(SeriesOrderSource::Title));
}

#[test]
fn volume_markers_and_ranges_keep_volume_as_primary() {
    let resolved = resolve_series_order(&input(
        "Vol. 21 [Caps. 180-188]",
        "Vol. 21 [Caps. 180-188].cbz",
        None,
        None,
    ));
    assert_eq!(resolved.order, Some(21.0));
    assert_eq!(resolved.volume, Some(21.0));
    assert_eq!(resolved.chapter, None);
    assert_eq!(resolved.kind, SeriesOrderKind::Volume);
}

#[test]
fn unnumbered_extras_sort_after_numbered_works() {
    let numbered = resolve_series_order(&input("c010: Finale", "c010.cbz", None, None));
    let bonus = resolve_series_order(&input("Bonus Story", "Bonus Story.cbz", None, None));
    let unnumbered = resolve_series_order(&input("Untitled", "Untitled.cbz", None, None));
    assert_eq!(bonus.order, None);
    assert_eq!(bonus.kind, SeriesOrderKind::Extra);
    assert_eq!(unnumbered.kind, SeriesOrderKind::Unnumbered);
    assert!(numbered.sort_key < bonus.sort_key);
    assert!(bonus.sort_key < unnumbered.sort_key);
}

#[test]
fn natural_title_breaks_ties_digit_aware() {
    let march = resolve_series_order(&input("c003: March", "c003.cbz", None, None));
    let marching = resolve_series_order(&input("c003: Marching", "c003.cbz", None, None));
    assert_eq!(march.order, marching.order);
    assert!(march.sort_key < marching.sort_key);
    assert_eq!(natural_title_key("Title 2"), "title 000000000002");
    assert!(natural_title_key("Title 2") < natural_title_key("Title 10"));
}

#[test]
fn declared_metadata_is_preserved_unless_explicit_c_wins() {
    let declared =
        resolve_series_order(&input("Chapter Three", "Chapter 003.cbz", Some(7.0), None));
    assert_eq!(declared.order, Some(7.0));
    assert_eq!(declared.chapter, Some(7.0));
    assert_eq!(declared.source, Some(SeriesOrderSource::Metadata));

    let overridden = resolve_series_order(&input(
        "c003.1: Volume 1 Extras",
        "Volume 1 Extras.cbz",
        Some(1.0),
        Some(1.0),
    ));
    assert_eq!(overridden.order, Some(3.1));
    assert_eq!(overridden.source, Some(SeriesOrderSource::Title));
}

#[test]
fn books_never_invent_an_order_from_filenames() {
    let resolved = resolve_series_order(&SeriesOrderInput {
        media_type: "book",
        has_series: false,
        title: "Standalone",
        filename: "Volume 9.epub",
        declared_number: None,
        declared_volume: None,
        declared_source: SeriesOrderSource::Metadata,
    });
    assert_eq!(resolved.order, None);
    assert_eq!(resolved.volume, None);
    assert_eq!(resolved.chapter, None);
    assert_eq!(resolved.kind, SeriesOrderKind::Unnumbered);
}

#[test]
fn volume_extras_sort_after_their_main_volume() {
    let vol = resolve_series_order(&input("Volume 1", "Volume 1.cbz", None, Some(1.0)));
    let extra = resolve_series_order(&input(
        "Volume 1 Extras",
        "Volume 1 Extras.cbz",
        None,
        Some(1.0),
    ));
    let omake = resolve_series_order(&input(
        "Volume 1 Omake",
        "Volume 1 Omake.cbz",
        None,
        Some(1.0),
    ));
    assert_eq!(vol.kind, SeriesOrderKind::Volume);
    assert_eq!(extra.kind, SeriesOrderKind::Extra);
    assert_eq!(omake.kind, SeriesOrderKind::Extra);
    assert!(vol.sort_key < extra.sort_key);
    assert!(vol.sort_key < omake.sort_key);
}

#[test]
fn explicit_chapter_before_volume_beats_volume_only_metadata() {
    let resolved = resolve_series_order(&input(
        "Chapter 17 - Volume 6",
        "Chapter 17 - Volume 6.cbz",
        None,
        Some(6.0),
    ));
    assert_eq!(resolved.order, Some(17.0));
    assert_eq!(resolved.chapter, Some(17.0));
    assert_eq!(resolved.volume, Some(6.0));
    assert_eq!(resolved.kind, SeriesOrderKind::Chapter);
}

#[test]
fn legacy_backfill_recovers_leading_c_over_collapsed_volume() {
    let resolved =
        resolve_legacy_order("manga", "c019.1: Vol. 1", "c019.1 - Vol. 1.cbz", Some(1.0));
    assert_eq!(resolved.order, Some(19.1));
    assert_eq!(resolved.chapter, Some(19.1));
    assert_eq!(resolved.volume, Some(1.0));
    assert_eq!(resolved.kind, SeriesOrderKind::Chapter);
}
