//! Shared single-range HTTP `Range` parsing for media and raw-file handlers.
//!
//! Both [`super::media`] (in-memory covers/pages) and [`super::reader_extra`]
//! (streamed raw files) honour only one `bytes=` range — that is all the
//! readers request. Invalid, multi-range and out-of-bounds ranges are rejected
//! as [`ByteRangeRequest::Unsatisfiable`] so handlers answer `416` with
//! `Content-Range: bytes */<len>` instead of silently buffering the whole
//! representation as a `200` body. Non-`bytes` units are ignored and serve the
//! full representation (`200`), matching RFC 9110.

/// Parsed `Range: bytes=...` request for a representation of `total_len` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ByteRangeRequest {
    /// No `Range` header (or a non-`bytes` unit): serve the whole representation.
    Full,
    /// One satisfiable inclusive byte range.
    Partial { start: u64, end: u64 },
    /// Malformed, multi-range, or unsatisfiable: answer `416`.
    Unsatisfiable,
}

/// Parses a single `bytes=` range for a representation of `total_len` bytes.
pub(crate) fn parse_byte_range(raw: Option<&str>, total_len: u64) -> ByteRangeRequest {
    let Some(raw) = raw else {
        return ByteRangeRequest::Full;
    };
    let trimmed = raw.trim();
    let Some(spec) = trimmed.strip_prefix("bytes=") else {
        return ByteRangeRequest::Full;
    };
    let spec = spec.trim();
    if spec.contains(',') {
        return ByteRangeRequest::Unsatisfiable;
    }
    let Some((start_raw, end_raw)) = spec.split_once('-') else {
        return ByteRangeRequest::Unsatisfiable;
    };
    let (start_raw, end_raw) = (start_raw.trim(), end_raw.trim());
    if start_raw.is_empty() {
        if end_raw.is_empty() || !end_raw.bytes().all(|byte| byte.is_ascii_digit()) {
            return ByteRangeRequest::Unsatisfiable;
        }
        let Ok(suffix) = end_raw.parse::<u64>() else {
            return ByteRangeRequest::Unsatisfiable;
        };
        if suffix == 0 || total_len == 0 {
            return ByteRangeRequest::Unsatisfiable;
        }
        let start = total_len.saturating_sub(suffix);
        return ByteRangeRequest::Partial {
            start,
            end: total_len - 1,
        };
    }
    if !start_raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return ByteRangeRequest::Unsatisfiable;
    }
    let Ok(start) = start_raw.parse::<u64>() else {
        return ByteRangeRequest::Unsatisfiable;
    };
    if start >= total_len {
        return ByteRangeRequest::Unsatisfiable;
    }
    let end = if end_raw.is_empty() {
        total_len - 1
    } else {
        if !end_raw.bytes().all(|byte| byte.is_ascii_digit()) {
            return ByteRangeRequest::Unsatisfiable;
        }
        let Ok(end) = end_raw.parse::<u64>() else {
            return ByteRangeRequest::Unsatisfiable;
        };
        end.min(total_len - 1)
    };
    if end < start {
        return ByteRangeRequest::Unsatisfiable;
    }
    ByteRangeRequest::Partial { start, end }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_range_parsing_accepts_valid_and_rejects_invalid_ranges() {
        assert_eq!(parse_byte_range(None, 100), ByteRangeRequest::Full);
        assert_eq!(
            parse_byte_range(Some("items=0-1"), 100),
            ByteRangeRequest::Full
        );
        assert_eq!(
            parse_byte_range(Some("bytes=0-9"), 100),
            ByteRangeRequest::Partial { start: 0, end: 9 }
        );
        assert_eq!(
            parse_byte_range(Some("bytes=90-"), 100),
            ByteRangeRequest::Partial { start: 90, end: 99 }
        );
        assert_eq!(
            parse_byte_range(Some("bytes=-10"), 100),
            ByteRangeRequest::Partial { start: 90, end: 99 }
        );
        assert_eq!(
            parse_byte_range(Some("bytes=5-999"), 100),
            ByteRangeRequest::Partial { start: 5, end: 99 }
        );
        for invalid in [
            "bytes=100-200",
            "bytes=5-2",
            "bytes=abc-def",
            "bytes=-0",
            "bytes=0-1,5-6",
            "bytes=7",
            "bytes=",
            "bytes=--",
            "bytes=+1-2",
        ] {
            assert_eq!(
                parse_byte_range(Some(invalid), 100),
                ByteRangeRequest::Unsatisfiable,
                "{invalid}"
            );
        }
        assert_eq!(
            parse_byte_range(Some("bytes=0-0"), 0),
            ByteRangeRequest::Unsatisfiable
        );
    }
}
