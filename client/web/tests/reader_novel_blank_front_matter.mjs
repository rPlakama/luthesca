/**
 * Luthesca W2-READER — blank front/back-matter phase for `reader_novel_e2e.mjs`.
 *
 * Fixture data for a work whose chapter 1 and chapter 4 are image-only spine
 * items (`word_count: 0`) while chapters 2–3 are readable, plus the phase that
 * drives the real reader through: first-readable open, next/prev skipping, the
 * non-colour front/back-matter markers in the chapter list, progress
 * persistence / exact resume and the blank-saved-position fallback.
 *
 * Extracted so the main runner stays inside the repo's < 800 LOC budget.
 */

const FILLER = [
  "The rain did not stop that evening.", "Salt clung to the windows.", "The harbor bell counted the hours.",
  "Gulls wheeled above the pier.", "A lamp burned in the customs house.", "The tide drew back and returned.",
  "Letters waited under the door.", "The orchard smelled of wet glass.",
];
const BLANK_IMAGE = '<div class="front-matter"><img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" alt="" width="1" height="1" /></div>';

function readableHtml(idx, title, paragraphs) {
  const parts = [`<h2>Chapter ${idx}: ${title}</h2>`];
  for (let index = 1; index <= paragraphs; index += 1) {
    parts.push(`<p>${FILLER[(index + idx) % FILLER.length]} ${FILLER[(index * 3 + idx) % FILLER.length]}</p>`);
  }
  return parts.join("");
}

export const BLANK_WORK_ID = "novel-blank";
const BLANK_CHAPTERS = [
  { idx: 1, title: "Chapter 1: Front matter", wordCount: 0, html: BLANK_IMAGE },
  // Long enough to scroll at 1440x900 so the block-4 resume anchor is real
  // (a chapter that fits the viewport always samples block 0).
  { idx: 2, title: "Chapter 2: Rainfall", wordCount: 640, html: readableHtml(2, "Rainfall", 40) },
  { idx: 3, title: "Chapter 3: The Glass Orchard", wordCount: 640, html: readableHtml(3, "The Glass Orchard", 40) },
  { idx: 4, title: "Chapter 4: Back matter", wordCount: 0, html: BLANK_IMAGE },
];
/** Raw spine count is intentionally larger than the materialized chapter rows. */
const RAW_SPINE_COUNT = 6;

export function blankWorkDetail(progress = null) {
  return {
    id: BLANK_WORK_ID, title: "The Blank-First Sea", author: "E2E Fixture", format: "epub",
    media_type: "novel", render_pipeline: "text", chapter_count: RAW_SPINE_COUNT,
    chapters: BLANK_CHAPTERS.map((chapter) => ({ idx: chapter.idx, title: chapter.title, page_count: 1, word_count: chapter.wordCount })),
    progress,
  };
}

export function blankChapterPayload(chapterIdx) {
  const chapter = BLANK_CHAPTERS.find((candidate) => candidate.idx === chapterIdx);
  if (!chapter) return null;
  return { chapter_idx: chapter.idx, title: chapter.title, html: chapter.html };
}

export async function phaseBlankFrontMatter({ page, check, fixture, stateOf, waitForNode, sleep, $text, reloadHarness }) {
  const evaluate = (expression) => page.evaluate(expression);
  const blankPuts = () => fixture.state.progressPuts.filter((entry) => entry.workId === BLANK_WORK_ID);
  // FEAT-05 removed the static `.novel-chapter-nav` bottom bar: chapter
  // movement now lives in the floating HUD arrows (`Previous chapter` /
  // `Next chapter` in continuous mode), matching the stretchy edge pull.
  const hudButtonExpression = (index) => `[...document.querySelectorAll(".novel-hud .novel-hud__button")].find((el) => ${index === 1 ? "/^next/i" : "/^previous/i"}.test(el.getAttribute("aria-label") ?? ""))`;
  const chapterButtons = () => evaluate(`(() => {
    const prev = ${hudButtonExpression(0)};
    const next = ${hudButtonExpression(1)};
    return {
      previousDisabled: Boolean(prev?.disabled), nextDisabled: Boolean(next?.disabled),
      prevLabel: prev?.getAttribute("aria-label") ?? null, nextLabel: next?.getAttribute("aria-label") ?? null,
    };
  })()`);
  const clickChapterButton = (index) => evaluate(`(() => {
    const button = ${hudButtonExpression(index)};
    button?.click();
    return Boolean(button);
  })()`);
  const waitChapterButtonDisabled = (index) => page.waitFor(
    `Boolean(${hudButtonExpression(index)}?.disabled)`, 8000, "chapter button disabled");
  async function initWith(options) {
    await evaluate(`window.__novelHarness.init(${JSON.stringify(options)})`);
    await page.waitFor("Boolean(window.__novelHarness.state())", 20000, "blank-work reader state");
  }
  async function openToc() {
    await evaluate("window.__handle.openToc(); true");
    await page.waitFor("document.querySelector('#novel-toc')?.open === true", 8000, "blank-work TOC");
    await sleep(220);
  }
  const tocSnapshot = () => evaluate(`(() => {
    const list = document.querySelector('.novel-toc__list');
    return {
      rows: list ? list.children.length : 0,
      buttons: list ? list.querySelectorAll('button').length : 0,
      blanks: list ? list.querySelectorAll('[data-blank="true"]').length : 0,
      badges: list ? [...list.querySelectorAll('.novel-toc__badge')].map((node) => node.textContent.trim()) : [],
      blankLabels: list ? [...list.querySelectorAll('[data-blank="true"]')].map((node) => node.getAttribute('aria-label')) : [],
      current: list ? [...list.querySelectorAll('[aria-current="true"]')].map((node) => node.textContent.replace(/\\s+/g, ' ').trim()) : [],
    };
  })()`);

  // 1) Fresh open (no saved position): land on the first readable chapter, not on
  //    the blank front matter; the blank row is never even fetched.
  fixture.state.progress.delete(BLANK_WORK_ID);
  await evaluate("localStorage.removeItem('novel-e2e-progress'); true");
  const getsBeforeOpen = fixture.state.chapterGets.length;
  await initWith({ workId: BLANK_WORK_ID, chapterIdx: 1 });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 2", 20000, "first readable chapter open");
  const fresh = await stateOf();
  check("blank front matter: open lands on the first readable chapter", fresh?.chapterIdx === 2 && fresh.blockCount > 0, `chapter ${fresh?.chapterIdx}, ${fresh?.blockCount ?? 0} blocks`);
  const proseLength = await evaluate("document.getElementById('novel-prose').textContent.trim().length");
  check("blank front matter: the initial render shows readable prose", proseLength > 100, `${proseLength} chars`);
  check("blank front matter: header counts the materialized chapter rows", (await $text(".novel-reader__kicker")) === "Chapter 2 of 4", await $text(".novel-reader__kicker"));
  const skipStatus = (await $text(".novel-status")) ?? "";
  check("blank front matter: a non-colour status announces the skipped chapter", /no readable text/i.test(skipStatus) && /chapter 2/i.test(skipStatus), skipStatus);
  const openGets = fixture.state.chapterGets.slice(getsBeforeOpen).filter((entry) => entry.work_id === BLANK_WORK_ID);
  check("blank front matter: the blank chapter 1 is never fetched on open", openGets.length > 0 && !openGets.some((entry) => entry.chapter_idx === 1), JSON.stringify(openGets.map((entry) => entry.chapter_idx)));
  await page.screenshot("novel-w2-blank-first-open");

  // 2) Chapter list keeps every row, marks blank ones with a text badge and does
  //    not make them navigation targets.
  await openToc();
  const toc = await tocSnapshot();
  check("chapter list keeps blank front/back-matter rows visible", toc.rows === 4 && toc.blanks === 2, JSON.stringify({ rows: toc.rows, blanks: toc.blanks }));
  check("blank rows carry a non-colour front/back matter marker", JSON.stringify(toc.badges) === JSON.stringify(["Front matter", "Back matter"]), JSON.stringify(toc.badges));
  check("blank rows are announced for assistive tech (aria-label)", toc.blankLabels.length === 2 && toc.blankLabels.every((label) => /no readable text/i.test(label ?? "")), JSON.stringify(toc.blankLabels));
  check("blank rows are not navigation targets; readable rows stay buttons", toc.buttons === 2, `buttons=${toc.buttons} rows=${toc.rows}`);
  check("chapter list marks the current readable chapter", toc.current.some((entry) => entry.startsWith("2")), JSON.stringify(toc.current));
  check("static bottom chapter nav is removed (FEAT-05)", (await evaluate("document.querySelectorAll('.novel-chapter-nav').length")) === 0);
  const hudA11y = await chapterButtons();
  check("floating HUD arrows label chapter navigation for assistive tech", hudA11y.prevLabel === "Previous chapter" && hudA11y.nextLabel === "Next chapter", JSON.stringify(hudA11y));
  await page.screenshot("novel-w2-blank-first-toc");
  await evaluate("document.getElementById('novel-toc').close(); true");

  // 3) Next/prev skip blank rows; the last readable chapter has no next target
  //    (no loop) and the first readable chapter has no previous target.
  await clickChapterButton(1);
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 3", 10000, "next readable chapter");
  await waitChapterButtonDisabled(1);
  check("next chapter skips toward the last readable chapter", (await stateOf()).chapterIdx === 3);
  check("last readable chapter disables next (blank back matter not enterable)", (await chapterButtons()).nextDisabled === true);
  await clickChapterButton(1);
  await sleep(500);
  const afterTailClick = await stateOf();
  check("no loop at the last readable chapter", afterTailClick.chapterIdx === 3 && (await chapterButtons()).nextDisabled, `chapter ${afterTailClick.chapterIdx}`);
  await clickChapterButton(0);
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 2", 10000, "previous readable chapter");
  await waitChapterButtonDisabled(0);
  check("previous chapter lands on the readable chapter", (await stateOf()).chapterIdx === 2);
  check("first readable chapter disables previous (blank front matter skipped)", (await chapterButtons()).previousDisabled === true);
  await clickChapterButton(0);
  await sleep(400);
  check("previous at the first readable chapter stays put", (await stateOf()).chapterIdx === 2);

  // 4) Progress saves against the readable chapter and resumes exactly on reopen.
  const meta = await evaluate("window.__handle.blockMeta()");
  const anchorBlock = Math.min(4, Math.max(0, meta.length - 1));
  const anchor = { block_idx: anchorBlock, char_offset: 0, pct: meta[anchorBlock]?.pct ?? 0 };
  await evaluate(`window.__handle.scrollToAnchor(${JSON.stringify(anchor)}); true`);
  await sleep(350);
  const putsBefore = blankPuts().length;
  await evaluate("window.__handle.saveProgress(); true");
  await waitForNode(() => blankPuts().length > putsBefore, 8000, "blank-work progress PUT");
  const saved = blankPuts().at(-1);
  check("progress is saved against the readable chapter", saved?.body?.chapter_idx === 2 && saved.body.block_idx === anchorBlock, JSON.stringify({ chapter: saved?.body?.chapter_idx, block: saved?.body?.block_idx }));
  await evaluate("localStorage.removeItem('novel-e2e-progress'); true");
  await reloadHarness();
  await initWith({ workId: BLANK_WORK_ID });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 2", 20000, "saved readable progress resume");
  const resumed = await stateOf();
  check("saved readable progress resumes exactly", resumed.chapterIdx === 2 && resumed.anchor?.block_idx === anchorBlock, JSON.stringify({ chapter: resumed.chapterIdx, block: resumed.anchor?.block_idx }));

  // 5) Saved progress on a blank row falls back to the first readable chapter.
  fixture.state.progress.set(BLANK_WORK_ID, { chapter_idx: 1, page_idx: 0, block_idx: 0, char_offset: 0, pct: 0, completed: false, updated_at: Date.now() });
  await evaluate("localStorage.removeItem('novel-e2e-progress'); true");
  const getsBeforeFallback = fixture.state.chapterGets.length;
  await initWith({ workId: BLANK_WORK_ID });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 2", 20000, "blank saved-progress fallback");
  const fallbackGets = fixture.state.chapterGets.slice(getsBeforeFallback).filter((entry) => entry.work_id === BLANK_WORK_ID);
  check("saved progress on a blank chapter falls back to the first readable chapter", (await stateOf()).chapterIdx === 2);
  check("blank fallback never fetches the blank chapter", !fallbackGets.some((entry) => entry.chapter_idx === 1), JSON.stringify(fallbackGets.map((entry) => entry.chapter_idx)));

  // 6) Markers survive the mobile / 200 %-zoom layouts (M3 48 dp, no overflow).
  const markerLayout = () => evaluate(`(() => {
    const list = document.querySelector('.novel-toc__list');
    const dialog = document.querySelector('#novel-toc');
    const rows = list ? [...list.children] : [];
    const badge = list?.querySelector('.novel-toc__badge');
    return {
      viewport: document.documentElement.clientWidth,
      scrollWidth: document.documentElement.scrollWidth,
      dialogFits: dialog ? dialog.scrollWidth <= dialog.clientWidth + 1 : false,
      minRowHeight: rows.length ? Math.round(Math.min(...rows.map((row) => row.getBoundingClientRect().height))) : 0,
      badgeText: badge ? badge.textContent.trim() : null,
      badgeInsideDialog: Boolean(badge && dialog && badge.getBoundingClientRect().right <= dialog.getBoundingClientRect().right + 1),
    };
  })()`);
  await page.setViewport(390, 844, true);
  await sleep(400);
  await openToc();
  const mobile = await markerLayout();
  check("blank markers stay readable and 48 dp tall at 390 px", mobile.scrollWidth <= mobile.viewport + 1 && mobile.dialogFits && mobile.minRowHeight >= 48, JSON.stringify(mobile));
  check("blank marker is not clipped in the mobile sheet", mobile.badgeText === "Front matter" && mobile.badgeInsideDialog, JSON.stringify({ badge: mobile.badgeText, inside: mobile.badgeInsideDialog }));
  await evaluate("document.getElementById('novel-toc').close(); true");
  await page.setViewport(195, 422, true);
  await sleep(400);
  await openToc();
  const zoomed = await markerLayout();
  check("blank markers stay inside the sheet at 200 % zoom (195 px viewport)", zoomed.scrollWidth <= zoomed.viewport + 1 && zoomed.dialogFits && zoomed.badgeInsideDialog, JSON.stringify(zoomed));
  await evaluate("document.getElementById('novel-toc').close(); true");
  await page.setViewport(1440, 900, false);

  // 7) Chapters without a `word_count` field keep the legacy behavior: every
  //    row stays readable, so a fixture/old-server work never looks all-blank.
  await initWith({ workId: "novel-2", chapterIdx: 1 });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 1", 15000, "legacy chapter metadata open");
  await page.waitFor(`Boolean(${hudButtonExpression(1)}?.disabled === false)`, 8000, "legacy next enabled");
  const legacy = await stateOf();
  check("chapter rows without word_count keep legacy navigation", legacy.chapterIdx === 1 && legacy.blockCount > 0 && legacy.chapterCount === 4, JSON.stringify({ chapter: legacy.chapterIdx, blocks: legacy.blockCount, chapters: legacy.chapterCount }));
  check("legacy chapter rows are not flagged as blank", await evaluate("document.querySelectorAll('.novel-toc__entry--blank').length") === 0);
}
