-- Publisher inline styles (text-align, indent, colour, ...) are now preserved by the
-- sanitizer. Drop cached chapters so they re-index lazily with that formatting.

DELETE FROM chapter_cache;
