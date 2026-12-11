/**
 * Resolved fit rectangle + canvas sizing returned to JS.
 */
export class FitResult {
    static __wrap(ptr) {
        const obj = Object.create(FitResult.prototype);
        obj.__wbg_ptr = ptr;
        FitResultFinalization.register(obj, obj.__wbg_ptr, obj);
        return obj;
    }
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        FitResultFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_fitresult_free(ptr, 0);
    }
    /**
     * Canvas backing-store height in device pixels.
     * @returns {number}
     */
    get canvas_height() {
        const ret = wasm.fitresult_canvas_height(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Canvas backing-store width in device pixels.
     * @returns {number}
     */
    get canvas_width() {
        const ret = wasm.fitresult_canvas_width(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Bitmap pixels → device pixels scale.
     * @returns {number}
     */
    get device_scale() {
        const ret = wasm.fitresult_device_scale(this.__wbg_ptr);
        return ret;
    }
    /**
     * Rendered height in CSS pixels.
     * @returns {number}
     */
    get height() {
        const ret = wasm.fitresult_height(this.__wbg_ptr);
        return ret;
    }
    /**
     * Bitmap pixels → CSS pixels scale.
     * @returns {number}
     */
    get scale() {
        const ret = wasm.fitresult_scale(this.__wbg_ptr);
        return ret;
    }
    /**
     * Rendered width in CSS pixels.
     * @returns {number}
     */
    get width() {
        const ret = wasm.fitresult_width(this.__wbg_ptr);
        return ret;
    }
    /**
     * Left offset in CSS pixels.
     * @returns {number}
     */
    get x() {
        const ret = wasm.fitresult_x(this.__wbg_ptr);
        return ret;
    }
    /**
     * Top offset in CSS pixels.
     * @returns {number}
     */
    get y() {
        const ret = wasm.fitresult_y(this.__wbg_ptr);
        return ret;
    }
}
if (Symbol.dispose) FitResult.prototype[Symbol.dispose] = FitResult.prototype.free;

/**
 * Virtualized library grid calculator: one instance per shell view, reused for
 * every scroll event.
 */
export class GridCalculator {
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        GridCalculatorFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_gridcalculator_free(ptr, 0);
    }
    /**
     * Computes the mounted slice at `scroll_top`.
     * @param {number} total_items
     * @param {number} viewport_width
     * @param {number} viewport_height
     * @param {number} scroll_top
     * @returns {GridSlice}
     */
    layout(total_items, viewport_width, viewport_height, scroll_top) {
        const ret = wasm.gridcalculator_layout(this.__wbg_ptr, total_items, viewport_width, viewport_height, scroll_top);
        return GridSlice.__wrap(ret);
    }
    /**
     * Builds a calculator from the responsive card knobs (see
     * [`GridConfig`]; hostile values are clamped on every layout).
     * @param {number} min_card_width
     * @param {number} card_aspect
     * @param {number} gap
     * @param {number} padding
     * @param {number} overscan_rows
     * @param {number} max_columns
     */
    constructor(min_card_width, card_aspect, gap, padding, overscan_rows, max_columns) {
        const ret = wasm.gridcalculator_new(min_card_width, card_aspect, gap, padding, overscan_rows, max_columns);
        this.__wbg_ptr = ret;
        GridCalculatorFinalization.register(this, this.__wbg_ptr, this);
        return this;
    }
}
if (Symbol.dispose) GridCalculator.prototype[Symbol.dispose] = GridCalculator.prototype.free;

/**
 * One mounted grid window (see [`GridWindow`]).
 */
export class GridSlice {
    static __wrap(ptr) {
        const obj = Object.create(GridSlice.prototype);
        obj.__wbg_ptr = ptr;
        GridSliceFinalization.register(obj, obj.__wbg_ptr, obj);
        return obj;
    }
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        GridSliceFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_gridslice_free(ptr, 0);
    }
    /**
     * Card height in CSS pixels.
     * @returns {number}
     */
    get cardHeight() {
        const ret = wasm.gridslice_cardHeight(this.__wbg_ptr);
        return ret;
    }
    /**
     * Card width in CSS pixels.
     * @returns {number}
     */
    get cardWidth() {
        const ret = wasm.gridslice_cardWidth(this.__wbg_ptr);
        return ret;
    }
    /**
     * Responsive column count.
     * @returns {number}
     */
    get columns() {
        const ret = wasm.gridslice_columns(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * One past the last mounted item index (exclusive).
     * @returns {number}
     */
    get end() {
        const ret = wasm.gridslice_end(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Item index of the `offset`-th mounted card.
     * @param {number} offset
     * @returns {number | undefined}
     */
    index(offset) {
        const ret = wasm.gridslice_index(this.__wbg_ptr, offset);
        return ret === Number.MAX_SAFE_INTEGER ? undefined : ret;
    }
    /**
     * Number of mounted cards.
     * @returns {number}
     */
    get length() {
        const ret = wasm.gridslice_length(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Flattened `[x0, y0, x1, y1, …]` coordinates for the mounted cards.
     * @returns {Float64Array}
     */
    positions() {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.gridslice_positions(retptr, this.__wbg_ptr);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var v1 = getArrayF64FromWasm0(r0, r1).slice();
            wasm.__wbindgen_export2(r0, r1 * 8, 8);
            return v1;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Total grid row count.
     * @returns {number}
     */
    get rows() {
        const ret = wasm.gridslice_rows(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * First mounted item index (inclusive).
     * @returns {number}
     */
    get start() {
        const ret = wasm.gridslice_start(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Height of the scroll content (spacer element).
     * @returns {number}
     */
    get totalHeight() {
        const ret = wasm.gridslice_totalHeight(this.__wbg_ptr);
        return ret;
    }
}
if (Symbol.dispose) GridSlice.prototype[Symbol.dispose] = GridSlice.prototype.free;

/**
 * Stateful ring prefetcher + `< 150 MiB` LRU bitmap budget.
 *
 * The Worker creates one instance per work, calls [`MangaRing::set_page`] on
 * every seek, reads [`MangaRing::window`] / [`MangaRing::priority`] to drive
 * fetches, and passes every decoded bitmap through [`MangaRing::insert`]:
 * the returned page indices are the ones whose `bitmap.close()` must be called.
 */
export class MangaRing {
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        MangaRingFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_mangaring_free(ptr, 0);
    }
    /**
     * Active decoded-bitmap ceiling in bytes.
     * @returns {number}
     */
    bytes_ceiling() {
        const ret = wasm.mangaring_bytes_ceiling(this.__wbg_ptr);
        return ret;
    }
    /**
     * Decoded bytes currently accounted to resident bitmaps.
     * @returns {number}
     */
    bytes_used() {
        const ret = wasm.mangaring_bytes_used(this.__wbg_ptr);
        return ret;
    }
    /**
     * `true` when the page's bitmap is resident.
     * @param {number} page
     * @returns {boolean}
     */
    contains(page) {
        const ret = wasm.mangaring_contains(this.__wbg_ptr, page);
        return ret !== 0;
    }
    /**
     * Current page (0-based), clamped to the work.
     * @returns {number}
     */
    get current() {
        const ret = wasm.mangaring_current(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Trims the budget to the ceiling, returning pages to close.
     * @returns {Uint32Array}
     */
    evict() {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.mangaring_evict(retptr, this.__wbg_ptr);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var v1 = getArrayU32FromWasm0(r0, r1).slice();
            wasm.__wbindgen_export2(r0, r1 * 4, 4);
            return v1;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Closes bitmaps outside the active ring window.
     * @returns {Uint32Array}
     */
    evict_outside() {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.mangaring_evict_outside(retptr, this.__wbg_ptr);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var v1 = getArrayU32FromWasm0(r0, r1).slice();
            wasm.__wbindgen_export2(r0, r1 * 4, 4);
            return v1;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Registers one decoded bitmap. The returned page indices must be closed.
     *
     * The page is only resident afterwards when the bitmap fits the ceiling;
     * the Worker checks [`MangaRing::contains`] to detect rejection.
     * @param {number} page
     * @param {number} bytes
     * @returns {Uint32Array}
     */
    insert(page, bytes) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.mangaring_insert(retptr, this.__wbg_ptr, page, bytes);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var v1 = getArrayU32FromWasm0(r0, r1).slice();
            wasm.__wbindgen_export2(r0, r1 * 4, 4);
            return v1;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * `true` when the page is a double-page scan (`width > height * 1.15`).
     * @param {number} width
     * @param {number} height
     * @returns {boolean}
     */
    is_wide_page(width, height) {
        const ret = wasm.mangaring_is_wide_page(this.__wbg_ptr, width, height);
        return ret !== 0;
    }
    /**
     * `ceiling_bytes <= 0` falls back to the §A.1.7 150 MiB ceiling.
     * @param {number} page_count
     * @param {number} ceiling_bytes
     */
    constructor(page_count, ceiling_bytes) {
        const ret = wasm.mangaring_new(page_count, ceiling_bytes);
        this.__wbg_ptr = ret;
        MangaRingFinalization.register(this, this.__wbg_ptr, this);
        return this;
    }
    /**
     * Number of pages in the work.
     * @returns {number}
     */
    get page_count() {
        const ret = wasm.mangaring_page_count(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Decode/fetch order (current page excluded).
     * @returns {Uint32Array}
     */
    priority() {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.mangaring_priority(retptr, this.__wbg_ptr);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var v1 = getArrayU32FromWasm0(r0, r1).slice();
            wasm.__wbindgen_export2(r0, r1 * 4, 4);
            return v1;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Removes one page from accounting (bitmap already closed).
     * @param {number} page
     * @returns {boolean}
     */
    remove(page) {
        const ret = wasm.mangaring_remove(this.__wbg_ptr, page);
        return ret !== 0;
    }
    /**
     * Resident pages (insertion order).
     * @returns {Uint32Array}
     */
    resident() {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.mangaring_resident(retptr, this.__wbg_ptr);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var v1 = getArrayU32FromWasm0(r0, r1).slice();
            wasm.__wbindgen_export2(r0, r1 * 4, 4);
            return v1;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Changes the ceiling at runtime (e.g. a memory-pressure profile).
     * @param {number} bytes
     */
    set_ceiling(bytes) {
        wasm.mangaring_set_ceiling(this.__wbg_ptr, bytes);
    }
    /**
     * Toggles the cover-page offset for double spreads.
     * @param {boolean} cover_alone
     */
    set_cover_alone(cover_alone) {
        wasm.mangaring_set_cover_alone(this.__wbg_ptr, cover_alone);
    }
    /**
     * Updates the reading direction (`0 = ltr`, `1 = rtl`, `2 = webtoon`).
     * @param {number} direction
     */
    set_direction(direction) {
        wasm.mangaring_set_direction(this.__wbg_ptr, direction);
    }
    /**
     * Updates the layout mode (`0 = single`, `1 = double`, `2 = webtoon`).
     * @param {number} mode
     */
    set_mode(mode) {
        wasm.mangaring_set_mode(this.__wbg_ptr, mode);
    }
    /**
     * Moves the prefetch ring to `page` and returns the pages whose
     * `bitmap.close()` should run because they left the ring window.
     * @param {number} page
     * @returns {Uint32Array}
     */
    set_page(page) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.mangaring_set_page(retptr, this.__wbg_ptr, page);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var v1 = getArrayU32FromWasm0(r0, r1).slice();
            wasm.__wbindgen_export2(r0, r1 * 4, 4);
            return v1;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Updates the work length (metadata may arrive after `init`).
     * @param {number} page_count
     */
    set_page_count(page_count) {
        wasm.mangaring_set_page_count(this.__wbg_ptr, page_count);
    }
    /**
     * Read-order page indices of the spread containing `page`; `wide` is a
     * per-page flag array (`1` = double-page scan) that may be shorter than the
     * work (unknown pages are treated as normal).
     * @param {number} page
     * @param {Uint8Array} wide
     * @returns {Uint32Array}
     */
    spread(page, wide) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            const ptr0 = passArray8ToWasm0(wide, wasm.__wbindgen_export3);
            const len0 = WASM_VECTOR_LEN;
            wasm.mangaring_spread(retptr, this.__wbg_ptr, page, ptr0, len0);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var v2 = getArrayU32FromWasm0(r0, r1).slice();
            wasm.__wbindgen_export2(r0, r1 * 4, 4);
            return v2;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Marks a page as most-recently-used (it was painted).
     * @param {number} page
     */
    touch(page) {
        wasm.mangaring_touch(this.__wbg_ptr, page);
    }
    /**
     * Ring window `[p-1 ..= p+4]` clipped to the work.
     * @returns {Uint32Array}
     */
    window() {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.mangaring_window(retptr, this.__wbg_ptr);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var v1 = getArrayU32FromWasm0(r0, r1).slice();
            wasm.__wbindgen_export2(r0, r1 * 4, 4);
            return v1;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
}
if (Symbol.dispose) MangaRing.prototype[Symbol.dispose] = MangaRing.prototype.free;

/**
 * Warm-night color-grading LUT (identity when `strength == 0`).
 */
export class NightLut {
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        NightLutFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_nightlut_free(ptr, 0);
    }
    /**
     * Returns a graded copy of an RGBA byte buffer (alpha preserved).
     *
     * Returning a new `Uint8Array` avoids wasm-bindgen's slice-borrow copy
     * semantics; the Worker writes it back into the `ImageData` buffer.
     * @param {Uint8Array} rgba
     * @returns {Uint8Array}
     */
    apply(rgba) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            const ptr0 = passArray8ToWasm0(rgba, wasm.__wbindgen_export3);
            const len0 = WASM_VECTOR_LEN;
            wasm.nightlut_apply(retptr, this.__wbg_ptr, ptr0, len0);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var v2 = getArrayU8FromWasm0(r0, r1).slice();
            wasm.__wbindgen_export2(r0, r1 * 1, 1);
            return v2;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * `true` when the LUT is the identity (nothing to grade).
     * @returns {boolean}
     */
    is_identity() {
        const ret = wasm.nightlut_is_identity(this.__wbg_ptr);
        return ret !== 0;
    }
    /**
     * Builds a LUT from `strength` (`0..=1`) and `warmth` (`-1..=1`).
     * @param {number} strength
     * @param {number} warmth
     */
    constructor(strength, warmth) {
        const ret = wasm.nightlut_new(strength, warmth);
        this.__wbg_ptr = ret;
        NightLutFinalization.register(this, this.__wbg_ptr, this);
        return this;
    }
}
if (Symbol.dispose) NightLut.prototype[Symbol.dispose] = NightLut.prototype.free;

/**
 * Deterministic block token stream of one sanitized chapter.
 */
export class NovelChapter {
    static __wrap(ptr) {
        const obj = Object.create(NovelChapter.prototype);
        obj.__wbg_ptr = ptr;
        NovelChapterFinalization.register(obj, obj.__wbg_ptr, obj);
        return obj;
    }
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        NovelChapterFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_novelchapter_free(ptr, 0);
    }
    /**
     * Unicode scalar count of block `index`'s plain text.
     * @param {number} index
     * @returns {number}
     */
    blockChars(index) {
        const ret = wasm.novelchapter_blockChars(this.__wbg_ptr, index);
        return ret >>> 0;
    }
    /**
     * Number of top-level blocks (server `BlockRef` count parity).
     * @returns {number}
     */
    get blockCount() {
        const ret = wasm.novelchapter_blockCount(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Exclusive UTF-8 byte end of block `index`'s outer HTML span.
     * @param {number} index
     * @returns {number}
     */
    blockHtmlEnd(index) {
        const ret = wasm.novelchapter_blockHtmlEnd(this.__wbg_ptr, index);
        return ret >>> 0;
    }
    /**
     * UTF-8 byte offset of block `index`'s opening tag (server `BlockRef` parity).
     * @param {number} index
     * @returns {number}
     */
    blockHtmlStart(index) {
        const ret = wasm.novelchapter_blockHtmlStart(this.__wbg_ptr, index);
        return ret >>> 0;
    }
    /**
     * Chapter character fraction where block `index` starts (`0.0..=1.0`).
     * @param {number} index
     * @returns {number}
     */
    blockPct(index) {
        const ret = wasm.novelchapter_blockPct(this.__wbg_ptr, index);
        return ret;
    }
    /**
     * Lower-case tag name block `index` was derived from (`p`, `h2`, …).
     * @param {number} index
     * @returns {string}
     */
    blockTag(index) {
        let deferred1_0;
        let deferred1_1;
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.novelchapter_blockTag(retptr, this.__wbg_ptr, index);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            deferred1_0 = r0;
            deferred1_1 = r1;
            return getStringFromWasm0(r0, r1);
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
            wasm.__wbindgen_export2(deferred1_0, deferred1_1, 1);
        }
    }
    /**
     * Plain text of block `index` (equal to the rendered DOM `textContent`).
     * @param {number} index
     * @returns {string}
     */
    blockText(index) {
        let deferred1_0;
        let deferred1_1;
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.novelchapter_blockText(retptr, this.__wbg_ptr, index);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            deferred1_0 = r0;
            deferred1_1 = r1;
            return getStringFromWasm0(r0, r1);
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
            wasm.__wbindgen_export2(deferred1_0, deferred1_1, 1);
        }
    }
    /**
     * UTF-8 byte length of block `index`'s plain text.
     * @param {number} index
     * @returns {number}
     */
    blockTextBytes(index) {
        const ret = wasm.novelchapter_blockTextBytes(this.__wbg_ptr, index);
        return ret >>> 0;
    }
    /**
     * Chapter index passed to [`tokenize_novel_chapter`].
     * @returns {number}
     */
    get chapterIdx() {
        const ret = wasm.novelchapter_chapterIdx(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * UTF-8 byte length of the tokenized HTML.
     * @returns {number}
     */
    get htmlLength() {
        const ret = wasm.novelchapter_htmlLength(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Total Unicode scalar count of the chapter plain text.
     * @returns {number}
     */
    get totalChars() {
        const ret = wasm.novelchapter_totalChars(this.__wbg_ptr);
        return ret >>> 0;
    }
}
if (Symbol.dispose) NovelChapter.prototype[Symbol.dispose] = NovelChapter.prototype.free;

/**
 * Stateful engine: one chapter token stream at the current geometry.
 */
export class NovelEngine {
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        NovelEngineFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_novelengine_free(ptr, 0);
    }
    /**
     * Builds the progress anchor for `(blockIdx, intra-block byte offset)`.
     * @param {number} block_idx
     * @param {number} char_offset
     * @returns {any}
     */
    anchorAt(block_idx, char_offset) {
        const ret = wasm.novelengine_anchorAt(this.__wbg_ptr, block_idx, char_offset);
        return takeObject(ret);
    }
    /**
     * Builds the progress anchor for a visual fraction into a block.
     * @param {number} block_idx
     * @param {number} fraction
     * @returns {any}
     */
    anchorAtFraction(block_idx, fraction) {
        const ret = wasm.novelengine_anchorAtFraction(this.__wbg_ptr, block_idx, fraction);
        return takeObject(ret);
    }
    /**
     * Number of blocks in the loaded chapter.
     * @returns {number}
     */
    get blockCount() {
        const ret = wasm.novelengine_blockCount(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Content-space height of block `index`.
     * @param {number} index
     * @returns {number}
     */
    blockHeight(index) {
        const ret = wasm.novelengine_blockHeight(this.__wbg_ptr, index);
        return ret;
    }
    /**
     * Content-space top of block `index` (`offsetTop` equivalent).
     * @param {number} index
     * @returns {number}
     */
    blockTop(index) {
        const ret = wasm.novelengine_blockTop(this.__wbg_ptr, index);
        return ret;
    }
    /**
     * O(1) exact `(blockIdx, charOffset, pct)` anchor of canvas page `page_idx`.
     * @param {number} page_idx
     * @returns {any}
     */
    canvasPageAnchor(page_idx) {
        const ret = wasm.novelengine_canvasPageAnchor(this.__wbg_ptr, page_idx);
        return takeObject(ret);
    }
    /**
     * Number of WASM-laid-out canvas pages (always `>= 1`).
     * @returns {number}
     */
    get canvasPageCount() {
        const ret = wasm.novelengine_canvasPageCount(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * O(log P) canvas page index containing `(blockIdx, charOffset)`.
     * @param {number} block_idx
     * @param {number} char_offset
     * @returns {number}
     */
    canvasPageForAnchor(block_idx, char_offset) {
        const ret = wasm.novelengine_canvasPageForAnchor(this.__wbg_ptr, block_idx, char_offset);
        return ret >>> 0;
    }
    /**
     * Content height in CSS pixels for the current geometry.
     * @returns {number}
     */
    get contentHeight() {
        const ret = wasm.novelengine_contentHeight(this.__wbg_ptr);
        return ret;
    }
    /**
     * Lays out and paginates the loaded chapter directly in WebAssembly for
     * Canvas2D rendering. Returns the page count (`>= 1`).
     * @param {CanvasRenderingContext2D} ctx
     * @param {number} width
     * @param {number} height
     * @param {number} font_size
     * @param {number} line_height
     * @param {number} col_gap
     * @param {number} columns
     * @param {string} font_family
     * @param {string} mono_family
     * @returns {number}
     */
    layoutCanvasPages(ctx, width, height, font_size, line_height, col_gap, columns, font_family, mono_family) {
        try {
            const ptr0 = passStringToWasm0(font_family, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len0 = WASM_VECTOR_LEN;
            const ptr1 = passStringToWasm0(mono_family, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len1 = WASM_VECTOR_LEN;
            const ret = wasm.novelengine_layoutCanvasPages(this.__wbg_ptr, addBorrowedObject(ctx), width, height, font_size, line_height, col_gap, columns, ptr0, len0, ptr1, len1);
            return ret >>> 0;
        } finally {
            heap[stack_pointer++] = undefined;
        }
    }
    /**
     * Loads a sanitized chapter; resets measured geometry to the estimate.
     * @param {number} chapter_idx
     * @param {string} html
     */
    loadChapter(chapter_idx, html) {
        const ptr0 = passStringToWasm0(html, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
        const len0 = WASM_VECTOR_LEN;
        wasm.novelengine_loadChapter(this.__wbg_ptr, chapter_idx, ptr0, len0);
    }
    /**
     * `true` once real DOM measurements replaced the typography estimate.
     * @returns {boolean}
     */
    get measured() {
        const ret = wasm.novelengine_measured(this.__wbg_ptr);
        return ret !== 0;
    }
    /**
     * Creates an empty engine (no chapter loaded, 1 empty page).
     */
    constructor() {
        const ret = wasm.novelengine_new();
        this.__wbg_ptr = ret;
        NovelEngineFinalization.register(this, this.__wbg_ptr, this);
        return this;
    }
    /**
     * Anchor at the first line of flipped page `page`.
     * @param {number} page
     * @returns {any}
     */
    pageAnchor(page) {
        const ret = wasm.novelengine_pageAnchor(this.__wbg_ptr, page);
        return takeObject(ret);
    }
    /**
     * Page containing a content-space offset.
     * @param {number} content_y
     * @returns {number}
     */
    pageAt(content_y) {
        const ret = wasm.novelengine_pageAt(this.__wbg_ptr, content_y);
        return ret >>> 0;
    }
    /**
     * Total flipped pages for the current geometry (always `>= 1`).
     * @returns {number}
     */
    get pageCount() {
        const ret = wasm.novelengine_pageCount(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * Bottom of flipped page `page` in content space (clamped into range).
     * @param {number} page
     * @returns {number}
     */
    pageEnd(page) {
        const ret = wasm.novelengine_pageEnd(this.__wbg_ptr, page);
        return ret;
    }
    /**
     * Top of flipped page `page` (clamped into range).
     * @param {number} page
     * @returns {number}
     */
    pageTop(page) {
        const ret = wasm.novelengine_pageTop(this.__wbg_ptr, page);
        return ret;
    }
    /**
     * Anchor + page for an arbitrary content-space offset (progress capture).
     * @param {number} content_y
     * @returns {any}
     */
    positionAt(content_y) {
        const ret = wasm.novelengine_positionAt(this.__wbg_ptr, content_y);
        return takeObject(ret);
    }
    /**
     * Paints page `page_idx` directly from WebAssembly onto `ctx` (< 1 ms).
     * @param {CanvasRenderingContext2D} ctx
     * @param {number} page_idx
     * @param {number} dpr
     * @param {string} bg
     * @param {string} fg
     * @param {string} muted
     * @param {string} accent
     * @param {string} border
     * @param {number} hl_block
     * @param {number} hl_start
     * @param {number} hl_end
     * @returns {boolean}
     */
    renderCanvasPage(ctx, page_idx, dpr, bg, fg, muted, accent, border, hl_block, hl_start, hl_end) {
        try {
            const ptr0 = passStringToWasm0(bg, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len0 = WASM_VECTOR_LEN;
            const ptr1 = passStringToWasm0(fg, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len1 = WASM_VECTOR_LEN;
            const ptr2 = passStringToWasm0(muted, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len2 = WASM_VECTOR_LEN;
            const ptr3 = passStringToWasm0(accent, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len3 = WASM_VECTOR_LEN;
            const ptr4 = passStringToWasm0(border, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len4 = WASM_VECTOR_LEN;
            const ret = wasm.novelengine_renderCanvasPage(this.__wbg_ptr, addBorrowedObject(ctx), page_idx, dpr, ptr0, len0, ptr1, len1, ptr2, len2, ptr3, len3, ptr4, len4, hl_block, hl_start, hl_end);
            return ret !== 0;
        } finally {
            heap[stack_pointer++] = undefined;
        }
    }
    /**
     * Resolves a saved anchor into both reader modes (exact scroll + page).
     * @param {number} block_idx
     * @param {number} char_offset
     * @param {number} pct
     * @returns {any}
     */
    resolve(block_idx, char_offset, pct) {
        const ret = wasm.novelengine_resolve(this.__wbg_ptr, block_idx, char_offset, pct);
        return takeObject(ret);
    }
    /**
     * In-chapter search ordered by document position.
     *
     * Each hit carries the DOM mapping (`charStart`/`charEnd`), the anchor
     * fields (`byteStart`/`byteEnd`/`pct`) and the restore geometry
     * (`contentY`/`pageIdx`) so the UI can highlight and jump without a
     * second lookup.
     * @param {string} query
     * @param {number} limit
     * @returns {any}
     */
    search(query, limit) {
        const ptr0 = passStringToWasm0(query, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.novelengine_search(this.__wbg_ptr, ptr0, len0, limit);
        return takeObject(ret);
    }
    /**
     * Installs browser-measured block boxes (`[top0, height0, top1, …]`).
     *
     * Returns `false` when the array length does not match the block count
     * (stale measurement); the previous layout is kept untouched.
     * @param {Float64Array} flat
     * @returns {boolean}
     */
    setMeasuredGeometry(flat) {
        const ptr0 = passArrayF64ToWasm0(flat, wasm.__wbindgen_export3);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.novelengine_setMeasuredGeometry(this.__wbg_ptr, ptr0, len0);
        return ret !== 0;
    }
    /**
     * Applies reader typography and recomputes the **estimated** layout.
     * @param {number} viewport_height
     * @param {number} viewport_width
     * @param {number} font_size
     * @param {number} line_height
     * @param {number} measure_ch
     * @param {number} columns
     */
    setMetrics(viewport_height, viewport_width, font_size, line_height, measure_ch, columns) {
        wasm.novelengine_setMetrics(this.__wbg_ptr, viewport_height, viewport_width, font_size, line_height, measure_ch, columns);
    }
    /**
     * Current page height in CSS pixels.
     * @returns {number}
     */
    get viewportHeight() {
        const ret = wasm.novelengine_viewportHeight(this.__wbg_ptr);
        return ret;
    }
}
if (Symbol.dispose) NovelEngine.prototype[Symbol.dispose] = NovelEngine.prototype.free;

/**
 * Spring pan/pinch-zoom camera used by the 60/120 fps render loop.
 */
export class PageCamera {
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        PageCameraFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_pagecamera_free(ptr, 0);
    }
    /**
     * Clamps pan so the artwork cannot leave the stage.
     * @param {number} content_width
     * @param {number} content_height
     * @param {number} viewport_width
     * @param {number} viewport_height
     */
    clamp(content_width, content_height, viewport_width, viewport_height) {
        wasm.pagecamera_clamp(this.__wbg_ptr, content_width, content_height, viewport_width, viewport_height);
    }
    /**
     * Starts an inertia fling (CSS px/s).
     * @param {number} velocity_x
     * @param {number} velocity_y
     */
    fling(velocity_x, velocity_y) {
        wasm.pagecamera_fling(this.__wbg_ptr, velocity_x, velocity_y);
    }
    /**
     * CSS `matrix(a, b, c, d, e, f)` values.
     * @returns {Float64Array}
     */
    matrix() {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.pagecamera_matrix(retptr, this.__wbg_ptr);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var v1 = getArrayF64FromWasm0(r0, r1).slice();
            wasm.__wbindgen_export2(r0, r1 * 8, 8);
            return v1;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Identity camera (1× zoom, centered).
     */
    constructor() {
        const ret = wasm.pagecamera_new();
        this.__wbg_ptr = ret;
        PageCameraFinalization.register(this, this.__wbg_ptr, this);
        return this;
    }
    /**
     * Adds a drag delta in CSS pixels.
     * @param {number} dx
     * @param {number} dy
     */
    pan_by(dx, dy) {
        wasm.pagecamera_pan_by(this.__wbg_ptr, dx, dy);
    }
    /**
     * Current horizontal pan in CSS pixels.
     * @returns {number}
     */
    get pan_x() {
        const ret = wasm.pagecamera_pan_x(this.__wbg_ptr);
        return ret;
    }
    /**
     * Current vertical pan in CSS pixels.
     * @returns {number}
     */
    get pan_y() {
        const ret = wasm.pagecamera_pan_y(this.__wbg_ptr);
        return ret;
    }
    /**
     * Returns to identity (1×, centered).
     */
    reset() {
        wasm.pagecamera_reset(this.__wbg_ptr);
    }
    /**
     * Sets pan immediately (call `clamp` afterwards).
     * @param {number} x
     * @param {number} y
     */
    set_pan(x, y) {
        wasm.pagecamera_set_pan(this.__wbg_ptr, x, y);
    }
    /**
     * Sets zoom immediately (clamped to `[1, 8]`).
     * @param {number} zoom
     */
    set_zoom(zoom) {
        wasm.pagecamera_set_zoom(this.__wbg_ptr, zoom);
    }
    /**
     * Advances the spring by `dt_ms` milliseconds; returns `true` while moving.
     * @param {number} dt_ms
     * @returns {boolean}
     */
    step(dt_ms) {
        const ret = wasm.pagecamera_step(this.__wbg_ptr, dt_ms);
        return ret !== 0;
    }
    /**
     * Current zoom factor.
     * @returns {number}
     */
    get zoom() {
        const ret = wasm.pagecamera_zoom(this.__wbg_ptr);
        return ret;
    }
    /**
     * Pinch/ctrl-wheel zoom keeping `(anchor_x, anchor_y)` fixed.
     * @param {number} factor
     * @param {number} anchor_x
     * @param {number} anchor_y
     */
    zoom_at(factor, anchor_x, anchor_y) {
        wasm.pagecamera_zoom_at(this.__wbg_ptr, factor, anchor_x, anchor_y);
    }
}
if (Symbol.dispose) PageCamera.prototype[Symbol.dispose] = PageCamera.prototype.free;

/**
 * Stateful Material 3 engine: settings knobs, dark/light palettes and the
 * 160 ms crossfade.
 */
export class WasmTheme {
    __destroy_into_raw() {
        const ptr = this.__wbg_ptr;
        this.__wbg_ptr = 0;
        WasmThemeFinalization.unregister(this);
        return ptr;
    }
    free() {
        const ptr = this.__destroy_into_raw();
        wasm.__wbg_wasmtheme_free(ptr, 0);
    }
    /**
     * Applies the server-cached `dark_json` / `light_json` palettes as 32
     * ARGB values each, in [`role_names`] order.
     * @param {Uint32Array} dark
     * @param {Uint32Array} light
     * @param {number} now_ms
     * @param {boolean} animate
     */
    applyArgbs(dark, light, now_ms, animate) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            const ptr0 = passArray32ToWasm0(dark, wasm.__wbindgen_export3);
            const len0 = WASM_VECTOR_LEN;
            const ptr1 = passArray32ToWasm0(light, wasm.__wbindgen_export3);
            const len1 = WASM_VECTOR_LEN;
            wasm.wasmtheme_applyArgbs(retptr, this.__wbg_ptr, ptr0, len0, ptr1, len1, now_ms, animate);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            if (r1) {
                throw takeObject(r0);
            }
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Applies an explicit server seed (`"#rrggbb"`) + colorfulness metric.
     * @param {string} hex
     * @param {number} colorfulness
     * @param {number} now_ms
     * @param {boolean} animate
     */
    applySeedHex(hex, colorfulness, now_ms, animate) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            const ptr0 = passStringToWasm0(hex, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len0 = WASM_VECTOR_LEN;
            wasm.wasmtheme_applySeedHex(retptr, this.__wbg_ptr, ptr0, len0, colorfulness, now_ms, animate);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            if (r1) {
                throw takeObject(r0);
            }
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Applies a scheme extracted from a tightly packed RGBA8 cover thumbnail
     * (transparent pixels ignored). The first application snaps.
     * @param {Uint8Array} rgba
     * @param {number} now_ms
     * @param {boolean} animate
     */
    applySeedRgba(rgba, now_ms, animate) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            const ptr0 = passArray8ToWasm0(rgba, wasm.__wbindgen_export3);
            const len0 = WASM_VECTOR_LEN;
            wasm.wasmtheme_applySeedRgba(retptr, this.__wbg_ptr, ptr0, len0, now_ms, animate);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            if (r1) {
                throw takeObject(r0);
            }
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * The 32 declarations painted at `now_ms` (call per animation frame).
     * @param {number} now_ms
     * @returns {string}
     */
    css(now_ms) {
        let deferred1_0;
        let deferred1_1;
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.wasmtheme_css(retptr, this.__wbg_ptr, now_ms);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            deferred1_0 = r0;
            deferred1_1 = r1;
            return getStringFromWasm0(r0, r1);
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
            wasm.__wbindgen_export2(deferred1_0, deferred1_1, 1);
        }
    }
    /**
     * Cache tag of the current knobs (must match the server's stored
     * `*_generator` columns before reusing cached hex maps).
     * @returns {string}
     */
    generator() {
        let deferred1_0;
        let deferred1_1;
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.wasmtheme_generator(retptr, this.__wbg_ptr);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            deferred1_0 = r0;
            deferred1_1 = r1;
            return getStringFromWasm0(r0, r1);
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
            wasm.__wbindgen_export2(deferred1_0, deferred1_1, 1);
        }
    }
    /**
     * Whether a crossfade is in flight at `now_ms`.
     * @param {number} now_ms
     * @returns {boolean}
     */
    isAnimating(now_ms) {
        const ret = wasm.wasmtheme_isAnimating(this.__wbg_ptr, now_ms);
        return ret !== 0;
    }
    /**
     * Active appearance mode (`"dark"`/`"light"`).
     * @returns {string}
     */
    get mode() {
        let deferred1_0;
        let deferred1_1;
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.wasmtheme_mode(retptr, this.__wbg_ptr);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            deferred1_0 = r0;
            deferred1_1 = r1;
            return getStringFromWasm0(r0, r1);
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
            wasm.__wbindgen_export2(deferred1_0, deferred1_1, 1);
        }
    }
    /**
     * Creates an engine showing the resting palette for `"dark"`/`"light"`.
     * @param {string} mode
     */
    constructor(mode) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            const ptr0 = passStringToWasm0(mode, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len0 = WASM_VECTOR_LEN;
            wasm.wasmtheme_new(retptr, ptr0, len0);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var r2 = getDataViewMemory0().getInt32(retptr + 4 * 2, true);
            if (r2) {
                throw takeObject(r1);
            }
            this.__wbg_ptr = r0;
            WasmThemeFinalization.register(this, this.__wbg_ptr, this);
            return this;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Restores the resting palette for `mode` without animating.
     * @param {string} mode
     * @param {number} now_ms
     */
    reset(mode, now_ms) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            const ptr0 = passStringToWasm0(mode, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len0 = WASM_VECTOR_LEN;
            wasm.wasmtheme_reset(retptr, this.__wbg_ptr, ptr0, len0, now_ms);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            if (r1) {
                throw takeObject(r0);
            }
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Number of `--md-sys-color-*` custom properties produced (32).
     * @returns {number}
     */
    get roleCount() {
        const ret = wasm.wasmtheme_roleCount(this.__wbg_ptr);
        return ret >>> 0;
    }
    /**
     * The complete `:root { … }` rule painted at `now_ms`.
     * @param {number} now_ms
     * @returns {string}
     */
    rule(now_ms) {
        let deferred1_0;
        let deferred1_1;
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.wasmtheme_rule(retptr, this.__wbg_ptr, now_ms);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            deferred1_0 = r0;
            deferred1_1 = r1;
            return getStringFromWasm0(r0, r1);
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
            wasm.__wbindgen_export2(deferred1_0, deferred1_1, 1);
        }
    }
    /**
     * `dark`, `dark`, `light`, … — the cached scheme seed when known.
     * @returns {string | undefined}
     */
    seed() {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.wasmtheme_seed(retptr, this.__wbg_ptr);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            let v1;
            if (r0 !== 0) {
                v1 = getStringFromWasm0(r0, r1);
                wasm.__wbindgen_export2(r0, r1 * 1, 1);
            }
            return v1;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Updates the Material contrast offset (`-1..=1`).
     * @param {number} contrast
     * @param {number} now_ms
     * @param {boolean} animate
     * @returns {boolean}
     */
    setContrast(contrast, now_ms, animate) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.wasmtheme_setContrast(retptr, this.__wbg_ptr, contrast, now_ms, animate);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var r2 = getDataViewMemory0().getInt32(retptr + 4 * 2, true);
            if (r2) {
                throw takeObject(r1);
            }
            return r0 !== 0;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Switches dark/light mode (crossfaded unless reduced motion).
     * @param {string} mode
     * @param {number} now_ms
     * @param {boolean} animate
     * @returns {boolean}
     */
    setMode(mode, now_ms, animate) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            const ptr0 = passStringToWasm0(mode, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len0 = WASM_VECTOR_LEN;
            wasm.wasmtheme_setMode(retptr, this.__wbg_ptr, ptr0, len0, now_ms, animate);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var r2 = getDataViewMemory0().getInt32(retptr + 4 * 2, true);
            if (r2) {
                throw takeObject(r1);
            }
            return r0 !== 0;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Enables the `prefers-reduced-motion` snap behaviour.
     * @param {boolean} reduce_motion
     */
    setReduceMotion(reduce_motion) {
        wasm.wasmtheme_setReduceMotion(this.__wbg_ptr, reduce_motion);
    }
    /**
     * Updates the HCT chroma offset (`-1` greyscale … `+1` doubled chroma).
     * @param {number} saturation
     * @param {number} now_ms
     * @param {boolean} animate
     * @returns {boolean}
     */
    setSaturation(saturation, now_ms, animate) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.wasmtheme_setSaturation(retptr, this.__wbg_ptr, saturation, now_ms, animate);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var r2 = getDataViewMemory0().getInt32(retptr + 4 * 2, true);
            if (r2) {
                throw takeObject(r1);
            }
            return r0 !== 0;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Updates the seed extraction mode (`"dominant"`, `"colorful"`).
     * @param {string} source
     * @param {number} now_ms
     * @param {boolean} animate
     * @returns {boolean}
     */
    setSource(source, now_ms, animate) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            const ptr0 = passStringToWasm0(source, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len0 = WASM_VECTOR_LEN;
            wasm.wasmtheme_setSource(retptr, this.__wbg_ptr, ptr0, len0, now_ms, animate);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var r2 = getDataViewMemory0().getInt32(retptr + 4 * 2, true);
            if (r2) {
                throw takeObject(r1);
            }
            return r0 !== 0;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Updates the palette spec (`"dms"`, `"2025"`, `"2021"`).
     * @param {string} spec
     * @param {number} now_ms
     * @param {boolean} animate
     * @returns {boolean}
     */
    setSpec(spec, now_ms, animate) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            const ptr0 = passStringToWasm0(spec, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len0 = WASM_VECTOR_LEN;
            wasm.wasmtheme_setSpec(retptr, this.__wbg_ptr, ptr0, len0, now_ms, animate);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var r2 = getDataViewMemory0().getInt32(retptr + 4 * 2, true);
            if (r2) {
                throw takeObject(r1);
            }
            return r0 !== 0;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Updates the scheme family (`"smart"`, `"vibrant"`, `"tonal_spot"`, …).
     * @param {string} variant
     * @param {number} now_ms
     * @param {boolean} animate
     * @returns {boolean}
     */
    setVariant(variant, now_ms, animate) {
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            const ptr0 = passStringToWasm0(variant, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
            const len0 = WASM_VECTOR_LEN;
            wasm.wasmtheme_setVariant(retptr, this.__wbg_ptr, ptr0, len0, now_ms, animate);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            var r2 = getDataViewMemory0().getInt32(retptr + 4 * 2, true);
            if (r2) {
                throw takeObject(r1);
            }
            return r0 !== 0;
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
        }
    }
    /**
     * Whether the crossfade has settled by `now_ms`.
     * @param {number} now_ms
     * @returns {boolean}
     */
    settled(now_ms) {
        const ret = wasm.wasmtheme_settled(this.__wbg_ptr, now_ms);
        return ret !== 0;
    }
    /**
     * The 32 settled declarations (the crossfade target).
     * @returns {string}
     */
    targetCss() {
        let deferred1_0;
        let deferred1_1;
        try {
            const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
            wasm.wasmtheme_targetCss(retptr, this.__wbg_ptr);
            var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
            var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
            deferred1_0 = r0;
            deferred1_1 = r1;
            return getStringFromWasm0(r0, r1);
        } finally {
            wasm.__wbindgen_add_to_stack_pointer(16);
            wasm.__wbindgen_export2(deferred1_0, deferred1_1, 1);
        }
    }
}
if (Symbol.dispose) WasmTheme.prototype[Symbol.dispose] = WasmTheme.prototype.free;

/**
 * Version of the `luthesca-wasm` crate, for the Admin diagnostics view.
 * @returns {string}
 */
export function crateVersion() {
    let deferred1_0;
    let deferred1_1;
    try {
        const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
        wasm.crateVersion(retptr);
        var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
        var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
        deferred1_0 = r0;
        deferred1_1 = r1;
        return getStringFromWasm0(r0, r1);
    } finally {
        wasm.__wbindgen_add_to_stack_pointer(16);
        wasm.__wbindgen_export2(deferred1_0, deferred1_1, 1);
    }
}

/**
 * Default grid knobs `[minCardWidth, cardAspect, gap, padding, overscanRows,
 * maxColumns]`, so JS and Rust cannot drift.
 * @returns {Float64Array}
 */
export function defaultGridConfig() {
    try {
        const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
        wasm.defaultGridConfig(retptr);
        var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
        var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
        var v1 = getArrayF64FromWasm0(r0, r1).slice();
        wasm.__wbindgen_export2(r0, r1 * 8, 8);
        return v1;
    } finally {
        wasm.__wbindgen_add_to_stack_pointer(16);
    }
}

/**
 * Convenience one-shot layout with the default responsive knobs.
 * @param {number} total_items
 * @param {number} viewport_width
 * @param {number} viewport_height
 * @param {number} scroll_top
 * @returns {GridSlice}
 */
export function layoutGrid(total_items, viewport_width, viewport_height, scroll_top) {
    const ret = wasm.layoutGrid(total_items, viewport_width, viewport_height, scroll_top);
    return GridSlice.__wrap(ret);
}

/**
 * Margin auto-crop detector: returns `[top, right, bottom, left]` source-pixel
 * insets for a row-major 8-bit luma buffer.
 * @param {Uint8Array} luma
 * @param {number} width
 * @param {number} height
 * @param {number} threshold
 * @returns {Uint32Array}
 */
export function manga_crop_insets(luma, width, height, threshold) {
    try {
        const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
        const ptr0 = passArray8ToWasm0(luma, wasm.__wbindgen_export3);
        const len0 = WASM_VECTOR_LEN;
        wasm.manga_crop_insets(retptr, ptr0, len0, width, height, threshold);
        var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
        var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
        var v2 = getArrayU32FromWasm0(r0, r1).slice();
        wasm.__wbindgen_export2(r0, r1 * 4, 4);
        return v2;
    } finally {
        wasm.__wbindgen_add_to_stack_pointer(16);
    }
}

/**
 * Margin auto-crop detector: returns the retained `[x, y, width, height]`
 * source rect, or an empty array when the page is blank.
 * @param {Uint8Array} luma
 * @param {number} width
 * @param {number} height
 * @param {number} threshold
 * @returns {Uint32Array}
 */
export function manga_crop_rect(luma, width, height, threshold) {
    try {
        const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
        const ptr0 = passArray8ToWasm0(luma, wasm.__wbindgen_export3);
        const len0 = WASM_VECTOR_LEN;
        wasm.manga_crop_rect(retptr, ptr0, len0, width, height, threshold);
        var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
        var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
        var v2 = getArrayU32FromWasm0(r0, r1).slice();
        wasm.__wbindgen_export2(r0, r1 * 4, 4);
        return v2;
    } finally {
        wasm.__wbindgen_add_to_stack_pointer(16);
    }
}

/**
 * Decoded RGBA footprint `width * height * 4` in bytes.
 * @param {number} width
 * @param {number} height
 * @returns {number}
 */
export function manga_decoded_bytes(width, height) {
    const ret = wasm.manga_decoded_bytes(width, height);
    return ret;
}

/**
 * DPR-aware page-fit rectangle (single page).
 * @param {number} bitmap_width
 * @param {number} bitmap_height
 * @param {number} viewport_width
 * @param {number} viewport_height
 * @param {number} dpr
 * @param {number} mode
 * @returns {FitResult}
 */
export function manga_page_fit(bitmap_width, bitmap_height, viewport_width, viewport_height, dpr, mode) {
    const ret = wasm.manga_page_fit(bitmap_width, bitmap_height, viewport_width, viewport_height, dpr, mode);
    return FitResult.__wrap(ret);
}

/**
 * Decode/fetch priority for the current page.
 * @param {number} page
 * @param {number} page_count
 * @param {number} mode
 * @param {number} direction
 * @param {boolean} cover_alone
 * @returns {Uint32Array}
 */
export function manga_prefetch_priority(page, page_count, mode, direction, cover_alone) {
    try {
        const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
        wasm.manga_prefetch_priority(retptr, page, page_count, mode, direction, cover_alone);
        var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
        var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
        var v1 = getArrayU32FromWasm0(r0, r1).slice();
        wasm.__wbindgen_export2(r0, r1 * 4, 4);
        return v1;
    } finally {
        wasm.__wbindgen_add_to_stack_pointer(16);
    }
}

/**
 * Ring window `[p-1 ..= p+4]` clipped to the work.
 * @param {number} page
 * @param {number} page_count
 * @returns {Uint32Array}
 */
export function manga_ring_window(page, page_count) {
    try {
        const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
        wasm.manga_ring_window(retptr, page, page_count);
        var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
        var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
        var v1 = getArrayU32FromWasm0(r0, r1).slice();
        wasm.__wbindgen_export2(r0, r1 * 4, 4);
        return v1;
    } finally {
        wasm.__wbindgen_add_to_stack_pointer(16);
    }
}

/**
 * Read-order page indices of the spread containing `page`.
 * @param {number} page
 * @param {number} page_count
 * @param {number} mode
 * @param {number} direction
 * @param {boolean} cover_alone
 * @param {Uint8Array} wide
 * @returns {Uint32Array}
 */
export function manga_spread(page, page_count, mode, direction, cover_alone, wide) {
    try {
        const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
        const ptr0 = passArray8ToWasm0(wide, wasm.__wbindgen_export3);
        const len0 = WASM_VECTOR_LEN;
        wasm.manga_spread(retptr, page, page_count, mode, direction, cover_alone, ptr0, len0);
        var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
        var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
        var v2 = getArrayU32FromWasm0(r0, r1).slice();
        wasm.__wbindgen_export2(r0, r1 * 4, 4);
        return v2;
    } finally {
        wasm.__wbindgen_add_to_stack_pointer(16);
    }
}

/**
 * DPR-aware page-fit rectangle for one half of a double spread.
 * @param {number} bitmap_width
 * @param {number} bitmap_height
 * @param {number} viewport_width
 * @param {number} viewport_height
 * @param {number} dpr
 * @param {number} mode
 * @returns {FitResult}
 */
export function manga_spread_fit(bitmap_width, bitmap_height, viewport_width, viewport_height, dpr, mode) {
    const ret = wasm.manga_spread_fit(bitmap_width, bitmap_height, viewport_width, viewport_height, dpr, mode);
    return FitResult.__wrap(ret);
}

/**
 * `true` when `width > height * 1.15` (double-page scan).
 * @param {number} width
 * @param {number} height
 * @returns {boolean}
 */
export function manga_wide_page(width, height) {
    const ret = wasm.manga_wide_page(width, height);
    return ret !== 0;
}

/**
 * The `PaletteMotion` crossfade duration in milliseconds (160, §B.1.2).
 * @returns {number}
 */
export function motionDurationMs() {
    const ret = wasm.motionDurationMs();
    return ret;
}

/**
 * Version of this engine, surfaced in reader diagnostics.
 * @returns {string}
 */
export function novelEngineVersion() {
    let deferred1_0;
    let deferred1_1;
    try {
        const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
        wasm.novelEngineVersion(retptr);
        var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
        var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
        deferred1_0 = r0;
        deferred1_1 = r1;
        return getStringFromWasm0(r0, r1);
    } finally {
        wasm.__wbindgen_add_to_stack_pointer(16);
        wasm.__wbindgen_export2(deferred1_0, deferred1_1, 1);
    }
}

/**
 * Default in-chapter search cap (`[i/N]` can display at most this many hits).
 * @returns {number}
 */
export function novelSearchLimit() {
    const ret = wasm.novelSearchLimit();
    return ret >>> 0;
}

/**
 * Monotonic `performance.now()` in milliseconds; falls back to `Date.now()`
 * in environments without `window.performance` (dedicated workers).
 * @returns {number}
 */
export function nowMs() {
    const ret = wasm.nowMs();
    return ret;
}

/**
 * `window.matchMedia("(prefers-reduced-motion: reduce)")`, `false` when the
 * browser has no `matchMedia` (e.g. a plain worker).
 * @returns {boolean}
 */
export function prefersReducedMotion() {
    const ret = wasm.prefersReducedMotion();
    return ret !== 0;
}

/**
 * The 32 M3 role names in palette order; JS uses this table to turn the
 * server's `dark_json` / `light_json` role maps into `Uint32Array`s for
 * [`WasmTheme::apply_argbs`].
 * @returns {string[]}
 */
export function roleNames() {
    try {
        const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
        wasm.roleNames(retptr);
        var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
        var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
        var v1 = getArrayJsValueFromWasm0(r0, r1);
        wasm.__wbindgen_export2(r0, r1 * 4, 4);
        return v1;
    } finally {
        wasm.__wbindgen_add_to_stack_pointer(16);
    }
}

/**
 * One-shot cover palette generation with default settings (preview/testing);
 * the stateful [`WasmTheme`] is the production path.
 * @param {Uint8Array} rgba
 * @param {string} mode
 * @returns {string}
 */
export function themeCssFromCover(rgba, mode) {
    let deferred4_0;
    let deferred4_1;
    try {
        const retptr = wasm.__wbindgen_add_to_stack_pointer(-16);
        const ptr0 = passArray8ToWasm0(rgba, wasm.__wbindgen_export3);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(mode, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
        const len1 = WASM_VECTOR_LEN;
        wasm.themeCssFromCover(retptr, ptr0, len0, ptr1, len1);
        var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
        var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
        var r2 = getDataViewMemory0().getInt32(retptr + 4 * 2, true);
        var r3 = getDataViewMemory0().getInt32(retptr + 4 * 3, true);
        var ptr3 = r0;
        var len3 = r1;
        if (r3) {
            ptr3 = 0; len3 = 0;
            throw takeObject(r2);
        }
        deferred4_0 = ptr3;
        deferred4_1 = len3;
        return getStringFromWasm0(ptr3, len3);
    } finally {
        wasm.__wbindgen_add_to_stack_pointer(16);
        wasm.__wbindgen_export2(deferred4_0, deferred4_1, 1);
    }
}

/**
 * @param {number} chapter_idx
 * @param {string} html
 * @returns {NovelChapter}
 */
export function tokenizeNovelChapter(chapter_idx, html) {
    const ptr0 = passStringToWasm0(html, wasm.__wbindgen_export3, wasm.__wbindgen_export4);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.tokenizeNovelChapter(chapter_idx, ptr0, len0);
    return NovelChapter.__wrap(ret);
}
function __wbg_get_imports() {
    const import0 = {
        __proto__: null,
        __wbg___wbindgen_is_undefined_6cff064c44e0d823: function(arg0) {
            const ret = getObject(arg0) === undefined;
            return ret;
        },
        __wbg___wbindgen_throw_bb96b2010945f0bc: function(arg0, arg1) {
            throw new Error(getStringFromWasm0(arg0, arg1));
        },
        __wbg_fillRect_3077c0e38eb34cd1: function(arg0, arg1, arg2, arg3, arg4) {
            getObject(arg0).fillRect(arg1, arg2, arg3, arg4);
        },
        __wbg_fillText_2ebd722b6f37129e: function() { return handleError(function (arg0, arg1, arg2, arg3, arg4) {
            getObject(arg0).fillText(getStringFromWasm0(arg1, arg2), arg3, arg4);
        }, arguments); },
        __wbg_getRandomValues_436a51d0629d84e1: function() { return handleError(function (arg0, arg1) {
            globalThis.crypto.getRandomValues(getArrayU8FromWasm0(arg0, arg1));
        }, arguments); },
        __wbg_instanceof_Window_5625ff9937037a38: function(arg0) {
            let result;
            try {
                result = getObject(arg0) instanceof Window;
            } catch (_) {
                result = false;
            }
            const ret = result;
            return ret;
        },
        __wbg_matchMedia_0e2963d34f3ddd40: function() { return handleError(function (arg0, arg1, arg2) {
            const ret = getObject(arg0).matchMedia(getStringFromWasm0(arg1, arg2));
            return isLikeNone(ret) ? 0 : addHeapObject(ret);
        }, arguments); },
        __wbg_matches_72427e51457a4411: function(arg0) {
            const ret = getObject(arg0).matches;
            return ret;
        },
        __wbg_measureText_13aedbb9b35a9a0a: function() { return handleError(function (arg0, arg1, arg2) {
            const ret = getObject(arg0).measureText(getStringFromWasm0(arg1, arg2));
            return addHeapObject(ret);
        }, arguments); },
        __wbg_new_116be93542d39019: function() {
            const ret = new Array();
            return addHeapObject(ret);
        },
        __wbg_new_ebe3e0f6837f0879: function() {
            const ret = new Object();
            return addHeapObject(ret);
        },
        __wbg_now_2283802bfbda617e: function(arg0) {
            const ret = getObject(arg0).now();
            return ret;
        },
        __wbg_now_8b265300afd5f2b9: function() {
            const ret = Date.now();
            return ret;
        },
        __wbg_performance_821a3767f0dce300: function(arg0) {
            const ret = getObject(arg0).performance;
            return isLikeNone(ret) ? 0 : addHeapObject(ret);
        },
        __wbg_push_adb0107829f02d75: function(arg0, arg1) {
            const ret = getObject(arg0).push(getObject(arg1));
            return ret;
        },
        __wbg_setTransform_af9c1fdc090e1259: function() { return handleError(function (arg0, arg1, arg2, arg3, arg4, arg5, arg6) {
            getObject(arg0).setTransform(arg1, arg2, arg3, arg4, arg5, arg6);
        }, arguments); },
        __wbg_set_8155bb79a948541b: function() { return handleError(function (arg0, arg1, arg2) {
            const ret = Reflect.set(getObject(arg0), getObject(arg1), getObject(arg2));
            return ret;
        }, arguments); },
        __wbg_set_fillStyle_52e75a25be60a3ff: function(arg0, arg1, arg2) {
            getObject(arg0).fillStyle = getStringFromWasm0(arg1, arg2);
        },
        __wbg_set_font_63f9cc44d4c6f102: function(arg0, arg1, arg2) {
            getObject(arg0).font = getStringFromWasm0(arg1, arg2);
        },
        __wbg_set_globalAlpha_7990fab00eb6c8f2: function(arg0, arg1) {
            getObject(arg0).globalAlpha = arg1;
        },
        __wbg_static_accessor_GLOBAL_THIS_466428f93b4eaa76: function() {
            const ret = typeof globalThis === 'undefined' ? null : globalThis;
            return isLikeNone(ret) ? 0 : addHeapObject(ret);
        },
        __wbg_static_accessor_GLOBAL_c7aea38d4de089bc: function() {
            const ret = typeof global === 'undefined' ? null : global;
            return isLikeNone(ret) ? 0 : addHeapObject(ret);
        },
        __wbg_static_accessor_SELF_42d4fae05e59267a: function() {
            const ret = typeof self === 'undefined' ? null : self;
            return isLikeNone(ret) ? 0 : addHeapObject(ret);
        },
        __wbg_static_accessor_WINDOW_e0db14a0eba6a812: function() {
            const ret = typeof window === 'undefined' ? null : window;
            return isLikeNone(ret) ? 0 : addHeapObject(ret);
        },
        __wbg_width_64eb09b40bf1526e: function(arg0) {
            const ret = getObject(arg0).width;
            return ret;
        },
        __wbindgen_cast_0000000000000001: function(arg0) {
            // Cast intrinsic for `F64 -> Externref`.
            const ret = arg0;
            return addHeapObject(ret);
        },
        __wbindgen_cast_0000000000000002: function(arg0, arg1) {
            // Cast intrinsic for `Ref(String) -> Externref`.
            const ret = getStringFromWasm0(arg0, arg1);
            return addHeapObject(ret);
        },
        __wbindgen_object_clone_ref: function(arg0) {
            const ret = getObject(arg0);
            return addHeapObject(ret);
        },
        __wbindgen_object_drop_ref: function(arg0) {
            takeObject(arg0);
        },
    };
    return {
        __proto__: null,
        "./luthesca_wasm_bg.js": import0,
    };
}

const FitResultFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_fitresult_free(ptr, 1));
const GridCalculatorFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_gridcalculator_free(ptr, 1));
const GridSliceFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_gridslice_free(ptr, 1));
const MangaRingFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_mangaring_free(ptr, 1));
const NightLutFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_nightlut_free(ptr, 1));
const NovelChapterFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_novelchapter_free(ptr, 1));
const NovelEngineFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_novelengine_free(ptr, 1));
const PageCameraFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_pagecamera_free(ptr, 1));
const WasmThemeFinalization = (typeof FinalizationRegistry === 'undefined')
    ? { register: () => {}, unregister: () => {} }
    : new FinalizationRegistry(ptr => wasm.__wbg_wasmtheme_free(ptr, 1));

function addHeapObject(obj) {
    if (heap_next === heap.length) heap.push(heap.length + 1);
    const idx = heap_next;
    heap_next = heap[idx];

    heap[idx] = obj;
    return idx;
}

function addBorrowedObject(obj) {
    if (stack_pointer == 1) throw new Error('out of js stack');
    heap[--stack_pointer] = obj;
    return stack_pointer;
}

function dropObject(idx) {
    if (idx < 1028) return;
    heap[idx] = heap_next;
    heap_next = idx;
}

function getArrayF64FromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return getFloat64ArrayMemory0().subarray(ptr / 8, ptr / 8 + len);
}

function getArrayJsValueFromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    const mem = getDataViewMemory0();
    const result = [];
    for (let i = ptr; i < ptr + 4 * len; i += 4) {
        result.push(takeObject(mem.getUint32(i, true)));
    }
    return result;
}

function getArrayU32FromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return getUint32ArrayMemory0().subarray(ptr / 4, ptr / 4 + len);
}

function getArrayU8FromWasm0(ptr, len) {
    ptr = ptr >>> 0;
    return getUint8ArrayMemory0().subarray(ptr / 1, ptr / 1 + len);
}

let cachedDataViewMemory0 = null;
function getDataViewMemory0() {
    if (cachedDataViewMemory0 === null || cachedDataViewMemory0.buffer.detached === true || (cachedDataViewMemory0.buffer.detached === undefined && cachedDataViewMemory0.buffer !== wasm.memory.buffer)) {
        cachedDataViewMemory0 = new DataView(wasm.memory.buffer);
    }
    return cachedDataViewMemory0;
}

let cachedFloat64ArrayMemory0 = null;
function getFloat64ArrayMemory0() {
    if (cachedFloat64ArrayMemory0 === null || cachedFloat64ArrayMemory0.byteLength === 0) {
        cachedFloat64ArrayMemory0 = new Float64Array(wasm.memory.buffer);
    }
    return cachedFloat64ArrayMemory0;
}

function getStringFromWasm0(ptr, len) {
    return decodeText(ptr >>> 0, len);
}

let cachedUint32ArrayMemory0 = null;
function getUint32ArrayMemory0() {
    if (cachedUint32ArrayMemory0 === null || cachedUint32ArrayMemory0.byteLength === 0) {
        cachedUint32ArrayMemory0 = new Uint32Array(wasm.memory.buffer);
    }
    return cachedUint32ArrayMemory0;
}

let cachedUint8ArrayMemory0 = null;
function getUint8ArrayMemory0() {
    if (cachedUint8ArrayMemory0 === null || cachedUint8ArrayMemory0.byteLength === 0) {
        cachedUint8ArrayMemory0 = new Uint8Array(wasm.memory.buffer);
    }
    return cachedUint8ArrayMemory0;
}

function getObject(idx) { return heap[idx]; }

function handleError(f, args) {
    try {
        return f.apply(this, args);
    } catch (e) {
        wasm.__wbindgen_export(addHeapObject(e));
    }
}

let heap = new Array(1024).fill(undefined);
heap.push(undefined, null, true, false);

let heap_next = heap.length;

function isLikeNone(x) {
    return x === undefined || x === null;
}

function passArray32ToWasm0(arg, malloc) {
    const ptr = malloc(arg.length * 4, 4) >>> 0;
    getUint32ArrayMemory0().set(arg, ptr / 4);
    WASM_VECTOR_LEN = arg.length;
    return ptr;
}

function passArray8ToWasm0(arg, malloc) {
    const ptr = malloc(arg.length * 1, 1) >>> 0;
    getUint8ArrayMemory0().set(arg, ptr / 1);
    WASM_VECTOR_LEN = arg.length;
    return ptr;
}

function passArrayF64ToWasm0(arg, malloc) {
    const ptr = malloc(arg.length * 8, 8) >>> 0;
    getFloat64ArrayMemory0().set(arg, ptr / 8);
    WASM_VECTOR_LEN = arg.length;
    return ptr;
}

function passStringToWasm0(arg, malloc, realloc) {
    if (realloc === undefined) {
        const buf = cachedTextEncoder.encode(arg);
        const ptr = malloc(buf.length, 1) >>> 0;
        getUint8ArrayMemory0().subarray(ptr, ptr + buf.length).set(buf);
        WASM_VECTOR_LEN = buf.length;
        return ptr;
    }

    let len = arg.length;
    let ptr = malloc(len, 1) >>> 0;

    const mem = getUint8ArrayMemory0();

    let offset = 0;

    for (; offset < len; offset++) {
        const code = arg.charCodeAt(offset);
        if (code > 0x7F) break;
        mem[ptr + offset] = code;
    }
    if (offset !== len) {
        if (offset !== 0) {
            arg = arg.slice(offset);
        }
        ptr = realloc(ptr, len, len = offset + arg.length * 3, 1) >>> 0;
        const view = getUint8ArrayMemory0().subarray(ptr + offset, ptr + len);
        const ret = cachedTextEncoder.encodeInto(arg, view);

        offset += ret.written;
        ptr = realloc(ptr, len, offset, 1) >>> 0;
    }

    WASM_VECTOR_LEN = offset;
    return ptr;
}

let stack_pointer = 1024;

function takeObject(idx) {
    const ret = getObject(idx);
    dropObject(idx);
    return ret;
}

let cachedTextDecoder = new TextDecoder('utf-8', { ignoreBOM: true, fatal: true });
cachedTextDecoder.decode();
const MAX_SAFARI_DECODE_BYTES = 2146435072;
let numBytesDecoded = 0;
function decodeText(ptr, len) {
    numBytesDecoded += len;
    if (numBytesDecoded >= MAX_SAFARI_DECODE_BYTES) {
        cachedTextDecoder = new TextDecoder('utf-8', { ignoreBOM: true, fatal: true });
        cachedTextDecoder.decode();
        numBytesDecoded = len;
    }
    return cachedTextDecoder.decode(getUint8ArrayMemory0().subarray(ptr, ptr + len));
}

const cachedTextEncoder = new TextEncoder();

if (!('encodeInto' in cachedTextEncoder)) {
    cachedTextEncoder.encodeInto = function (arg, view) {
        const buf = cachedTextEncoder.encode(arg);
        view.set(buf);
        return {
            read: arg.length,
            written: buf.length
        };
    };
}

let WASM_VECTOR_LEN = 0;

let wasmModule, wasmInstance, wasm;
function __wbg_finalize_init(instance, module) {
    wasmInstance = instance;
    wasm = instance.exports;
    wasmModule = module;
    cachedDataViewMemory0 = null;
    cachedFloat64ArrayMemory0 = null;
    cachedUint32ArrayMemory0 = null;
    cachedUint8ArrayMemory0 = null;
    return wasm;
}

async function __wbg_load(module, imports) {
    if (typeof Response === 'function' && module instanceof Response) {
        if (!module.ok) {
            throw new Error(`failed to fetch Wasm: ${module.status} ${module.statusText} fetching '${module.url}'`);
        }

        if (typeof WebAssembly.instantiateStreaming === 'function') {
            try {
                return await WebAssembly.instantiateStreaming(module, imports);
            } catch (e) {
                const validResponse = expectedResponseType(module.type);

                if (validResponse && module.headers.get('Content-Type') !== 'application/wasm') {
                    console.warn("`WebAssembly.instantiateStreaming` failed because your server does not serve Wasm with `application/wasm` MIME type. Falling back to `WebAssembly.instantiate` which is slower. Original error:\n", e);

                } else { throw e; }
            }
        }

        const bytes = await module.arrayBuffer();
        return await WebAssembly.instantiate(bytes, imports);
    } else {
        const instance = await WebAssembly.instantiate(module, imports);

        if (instance instanceof WebAssembly.Instance) {
            return { instance, module };
        } else {
            return instance;
        }
    }

    function expectedResponseType(type) {
        switch (type) {
            case 'basic': case 'cors': case 'default': return true;
        }
        return false;
    }
}

function initSync(module) {
    if (wasm !== undefined) return wasm;


    if (module !== undefined) {
        if (Object.getPrototypeOf(module) === Object.prototype) {
            ({module} = module)
        } else {
            console.warn('using deprecated parameters for `initSync()`; pass a single object instead')
        }
    }

    const imports = __wbg_get_imports();
    if (!(module instanceof WebAssembly.Module)) {
        module = new WebAssembly.Module(module);
    }
    const instance = new WebAssembly.Instance(module, imports);
    return __wbg_finalize_init(instance, module);
}

async function __wbg_init(module_or_path) {
    if (wasm !== undefined) return wasm;


    if (module_or_path !== undefined) {
        if (Object.getPrototypeOf(module_or_path) === Object.prototype) {
            ({module_or_path} = module_or_path)
        } else {
            console.warn('using deprecated parameters for the initialization function; pass a single object instead')
        }
    }

    if (module_or_path === undefined) {
        module_or_path = new URL('luthesca_wasm_bg.wasm', import.meta.url);
    }
    const imports = __wbg_get_imports();

    if (typeof module_or_path === 'string' || (typeof Request === 'function' && module_or_path instanceof Request) || (typeof URL === 'function' && module_or_path instanceof URL)) {
        module_or_path = fetch(module_or_path);
    }

    const { instance, module } = await __wbg_load(await module_or_path, imports);

    return __wbg_finalize_init(instance, module);
}

export { initSync, __wbg_init as default };
