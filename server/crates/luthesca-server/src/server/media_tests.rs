use super::*;
use axum::http::HeaderValue;

fn headers_with(name: header::HeaderName, value: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(name, HeaderValue::from_str(value).expect("header value"));
    headers
}

#[test]
fn range_parsing_supports_the_reader_cases() {
    let len = 100;
    assert_eq!(
        range_from_headers(&headers_with(header::RANGE, "bytes=0-9"), len),
        RangeResult::Partial(ByteRange { start: 0, end: 9 })
    );
    assert_eq!(
        range_from_headers(&headers_with(header::RANGE, "bytes=90-"), len),
        RangeResult::Partial(ByteRange { start: 90, end: 99 })
    );
    assert_eq!(
        range_from_headers(&headers_with(header::RANGE, "bytes=-10"), len),
        RangeResult::Partial(ByteRange { start: 90, end: 99 })
    );
    assert_eq!(
        range_from_headers(&headers_with(header::RANGE, "bytes=5-999"), len),
        RangeResult::Partial(ByteRange { start: 5, end: 99 })
    );
    assert_eq!(
        range_from_headers(&headers_with(header::RANGE, "bytes=100-200"), len),
        RangeResult::Unsatisfiable
    );
    assert_eq!(
        range_from_headers(&headers_with(header::RANGE, "bytes=0-1,5-6"), len),
        RangeResult::Unsatisfiable
    );
    assert_eq!(
        range_from_headers(&headers_with(header::RANGE, "items=0-1"), len),
        RangeResult::Full
    );
    assert_eq!(
        range_from_headers(&headers_with(header::RANGE, "bytes=7"), len),
        RangeResult::Unsatisfiable
    );
    assert_eq!(
        range_from_headers(&HeaderMap::new(), len),
        RangeResult::Full
    );
}

#[test]
fn if_none_match_is_weak_and_wildcard_aware() {
    let etag = "\"page-abc\"";
    assert!(if_none_match_matches(
        &headers_with(header::IF_NONE_MATCH, "\"page-abc\""),
        etag
    ));
    assert!(if_none_match_matches(
        &headers_with(header::IF_NONE_MATCH, "W/\"page-abc\""),
        etag
    ));
    assert!(if_none_match_matches(
        &headers_with(header::IF_NONE_MATCH, "\"other\", \"page-abc\""),
        etag
    ));
    assert!(if_none_match_matches(
        &headers_with(header::IF_NONE_MATCH, "*"),
        etag
    ));
    assert!(!if_none_match_matches(
        &headers_with(header::IF_NONE_MATCH, "\"other\""),
        etag
    ));
    assert!(!if_none_match_matches(&HeaderMap::new(), etag));
}

#[test]
fn max_edge_is_parsed_clamped_to_render_bounds() {
    let headers = HeaderMap::new();
    assert_eq!(
        accept_caps_with_max_edge(&headers, None)
            .expect("default caps")
            .max_edge,
        AcceptCaps::DEFAULT_MAX_EDGE
    );
    assert_eq!(
        accept_caps_with_max_edge(&headers, Some("100"))
            .expect("low hint")
            .max_edge,
        640
    );
    assert_eq!(
        accept_caps_with_max_edge(&headers, Some("1432"))
            .expect("bucket 1440")
            .max_edge,
        1440
    );
    assert_eq!(
        accept_caps_with_max_edge(&headers, Some("1433"))
            .expect("bucket 1440")
            .max_edge,
        1440
    );
    assert_eq!(
        accept_caps_with_max_edge(&headers, Some("999999"))
            .expect("high hint")
            .max_edge,
        2400
    );
    let raw_caps = accept_caps_with_max_edge(&headers, Some("raw")).expect("raw hint");
    assert_eq!(raw_caps.max_edge, u32::MAX);
    assert!(raw_caps.raw);
    assert_eq!(
        accept_caps_with_max_edge(&headers, Some("  "))
            .expect("blank hint")
            .max_edge,
        AcceptCaps::DEFAULT_MAX_EDGE
    );
    assert!(accept_caps_with_max_edge(&headers, Some("abc")).is_err());
}

#[test]
fn cover_sizes_and_indexes_are_strict() {
    assert_eq!(CoverSize::parse(None).expect("default"), CoverSize::Thumb);
    assert_eq!(
        CoverSize::parse(Some("full")).expect("full"),
        CoverSize::Full
    );
    assert!(CoverSize::parse(Some("medium")).is_err());
    assert_eq!(parse_index("0").expect("zero"), 0);
    assert!(parse_index("-1").is_err());
    assert!(parse_index("abc").is_err());
}
