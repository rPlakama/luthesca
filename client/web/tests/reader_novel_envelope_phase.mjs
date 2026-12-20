/**
 * Luthesca T5.3 — extracted chapter-fetch envelope phase for `reader_novel_e2e.mjs`.
 *
 * Kept in its own module so the main runner stays inside the repo's < 800 LOC
 * modularity budget; the assertions and behavior are unchanged.
 */

export async function phaseChapterEnvelope({ page, check, stateOf, sleep, chapters, workId, expectedTitle }) {
  await page.evaluate(`window.__novelHarness.init({ workId: ${JSON.stringify(workId)}, chapterIdx: 1, networkOnly: true })`);
  await sleep(350);
  const state = await stateOf();
  const proseText = await page.evaluate("document.getElementById('novel-prose').textContent");
  const expectedText = chapters.get(1).html.replace(/<[^>]*>/g, "");
  const jsonMarkers = ['"chapter"', '"html"', "chapter_idx", '"blocks"'].some((marker) => proseText.includes(marker));
  check("direct-fetch fallback unwraps the {chapter:{html}} envelope (exact prose, no JSON)", state !== null && state.blockCount === chapters.get(1).blocks.length && state.workTitle === expectedTitle && proseText === expectedText && !jsonMarkers, `${state?.blockCount ?? 0} blocks, prose ${proseText.length}/${expectedText.length} chars, jsonMarkers=${jsonMarkers}`);
  await page.evaluate("window.__novelHarness.init({})");
  await sleep(350);
}
