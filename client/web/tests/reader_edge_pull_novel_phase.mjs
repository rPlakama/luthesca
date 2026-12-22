/**
 * FEAT-04/05 phase for `reader_novel_e2e.mjs`: stretchy M3 edge pull on the
 * reflowable Novel reader.
 *
 * Exercises the real `reader_novel.js` + `reader_edge_pull.js` wiring through
 * the E2E harness: wheel/trackpad accumulation with the 220ms edge-arrival
 * dwell guard, touch/pointer drag, muted boundary pill ("Start"/"Finished"),
 * `aria-live` announcements, reduced-motion in-place crossfade, landing anchors
 * (pull backward = END of previous chapter/volume, pull forward = START, HUD /
 * keyboard = START) and multi-volume chaining through `onNavigateWork`.
 *
 * Extracted so `reader_novel_e2e.mjs` stays inside the `< 800` LOC budget.
 */

export async function phaseNovelEdgePull({ page, check, evaluate, sleep }) {
  const neighbors = {
    prev_work_id: "novel-0", prev_title: "Volume Zero",
    next_work_id: "novel-3", next_title: "Volume Three",
  };
  const stageInfo = () => evaluate(`(() => {
    const s = document.querySelector(".novel-stage");
    const st = window.__novelHarness.state();
    return { top: s.scrollTop, height: s.clientHeight, scrollHeight: s.scrollHeight,
      chapter: st.chapterIdx, page: st.pageIdx, pages: st.pageCount, mode: st.mode,
      atBottom: s.scrollTop + s.clientHeight >= s.scrollHeight - 6 };
  })()`);
  async function open(options, { resetTop = true } = {}) {
    await evaluate(`window.__novelHarness.init(${JSON.stringify(options)})`);
    await page.waitFor("window.__novelHarness.ready === true && document.querySelectorAll('.novel-block').length > 0", 20000, "novel edge-pull reader ready");
    if (resetTop) await evaluate("document.querySelector('.novel-stage').scrollTop = 0; true");
    await sleep(120);
  }
  async function scrollToBottom() {
    await evaluate("(() => { const s = document.querySelector('.novel-stage'); s.scrollTop = s.scrollHeight; s.dispatchEvent(new Event('scroll')); return true; })()");
    await sleep(160);
  }
  const wheelPull = (deltaY) => evaluate(`(async () => {
    const stage = document.querySelector(".novel-stage");
    const pill = () => document.querySelector(".reader-edge-pull__pill");
    const live = () => document.querySelector(".reader-edge-pull__live");
    const root = () => document.querySelector(".reader-edge-pull");
    const fire = () => stage.dispatchEvent(new WheelEvent("wheel", { deltaY: ${deltaY}, deltaX: 0, bubbles: true, cancelable: true }));
    fire(); // edge arrival starts the dwell clock
    await new Promise((resolve) => setTimeout(resolve, 30));
    const early = { earlyArmed: pill().dataset.armed ?? null, earlyNav: window.__nav, earlyHidden: root().hidden };
    await new Promise((resolve) => setTimeout(resolve, 230));
    for (let i = 0; i < 3; i += 1) {
      fire();
      await new Promise((resolve) => setTimeout(resolve, 130));
    }
    const seen = { ...early, hidden: root().hidden, armed: pill().dataset.armed ?? null, edge: pill().dataset.edge ?? null,
      muted: pill().dataset.muted ?? null, label: pill().textContent, live: live().textContent };
    await new Promise((resolve) => setTimeout(resolve, 450));
    return seen;
  })()`);
  const dragPull = (dy) => evaluate(`(async () => {
    const stage = document.querySelector(".novel-stage");
    const r = stage.getBoundingClientRect();
    const x = r.left + r.width / 2, y0 = r.top + Math.min(90, r.height * 0.18);
    const opts = (y) => ({ pointerId: 5, pointerType: "touch", isPrimary: true, bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0 });
    stage.dispatchEvent(new PointerEvent("pointerdown", opts(y0)));
    for (let i = 1; i <= 12; i += 1) {
      stage.dispatchEvent(new PointerEvent("pointermove", opts(y0 + ${dy} * i / 12)));
      await new Promise((resolve) => setTimeout(resolve, 8));
    }
    const root = document.querySelector(".reader-edge-pull");
    const pill = root.querySelector(".reader-edge-pull__pill");
    const live = root.querySelector(".reader-edge-pull__live");
    const seen = { armed: pill.dataset.armed, edge: pill.dataset.edge, muted: pill.dataset.muted, label: pill.textContent, live: live.textContent, hidden: root.hidden };
    stage.dispatchEvent(new PointerEvent("pointerup", opts(y0 + ${dy})));
    await new Promise((resolve) => setTimeout(resolve, 420));
    return seen;
  })()`);
  const pressKey = (key) => evaluate(`(() => { document.dispatchEvent(new KeyboardEvent("keydown", { key: ${JSON.stringify(key)}, bubbles: true, cancelable: true })); return true; })()`);

  // 1. Continuous wheel pull backward: dwell guard, arm, aria-live, landing at
  //    the END of the previous chapter.
  await open({ workId: "novel-1", chapterIdx: 2, mode: "continuous" });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 2", 12000, "chapter 2 open");
  const wheelBack = await wheelPull(-120);
  check("novel wheel: arrival dwell blocks premature arming", wheelBack.earlyArmed === null && wheelBack.earlyNav === null && wheelBack.earlyHidden === true, JSON.stringify({ earlyArmed: wheelBack.earlyArmed, earlyNav: wheelBack.earlyNav, earlyHidden: wheelBack.earlyHidden }));
  check("novel wheel: backward pull arms on the top edge with the Ch. 1 hint", wheelBack.armed === "true" && wheelBack.edge === "top" && wheelBack.label === "Ch. 1", JSON.stringify({ armed: wheelBack.armed, edge: wheelBack.edge, label: wheelBack.label }));
  check("novel wheel: aria-live announces the armed release target", /Release to open Ch\. 1/.test(wheelBack.live ?? ""), JSON.stringify(wheelBack.live));
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 1", 15000, "previous chapter after edge pull");
  await sleep(350);
  const landedEnd = await stageInfo();
  check("novel wheel: backward pull lands at the END of the previous chapter", landedEnd.chapter === 1 && landedEnd.mode === "continuous" && landedEnd.atBottom, JSON.stringify(landedEnd));

  // 2. Touch/pointer drag pulls the same stretchy arrow 1:1 (continuous top edge).
  await open({ workId: "novel-1", chapterIdx: 2, mode: "continuous" });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 2", 12000, "chapter 2 open (drag)");
  const dragBack = await dragPull(150);
  check("novel drag: touch drag arms the top edge pill with the Ch. 1 label", dragBack.edge === "top" && dragBack.armed === "true" && dragBack.muted === "false" && dragBack.label === "Ch. 1", JSON.stringify({ edge: dragBack.edge, armed: dragBack.armed, muted: dragBack.muted, label: dragBack.label }));
  check("novel drag: aria-live announces the drag release target", /Release to open Ch\. 1/.test(dragBack.live ?? ""), JSON.stringify(dragBack.live));
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 1", 15000, "previous chapter after drag");
  await sleep(350);
  check("novel drag: backward release lands at the END of the previous chapter", (await stageInfo()).atBottom);

  // 3. Multi-volume chaining backward: first chapter → previous volume at END.
  await open({ workId: "novel-1", chapterIdx: 1, mode: "continuous", neighbors });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 1", 12000, "chapter 1 open");
  const chainBack = await wheelPull(-120);
  check("novel chain: first chapter shows the previous volume title", chainBack.armed === "true" && chainBack.label === "Volume Zero" && /Release to open Volume Zero/.test(chainBack.live ?? ""), JSON.stringify({ armed: chainBack.armed, label: chainBack.label, live: chainBack.live }));
  await page.waitFor("Boolean(window.__nav)", 6000, "previous-volume handoff");
  const navBack = await evaluate("window.__nav");
  check("novel chain: backward pull hands off to the previous volume at END", navBack?.targetWorkId === "novel-0" && navBack?.position === "end", JSON.stringify(navBack));

  // 4. Multi-volume chaining forward: last chapter bottom → next volume at START.
  await open({ workId: "novel-1", chapterIdx: 4, mode: "continuous", neighbors });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 4", 12000, "chapter 4 open");
  await scrollToBottom();
  const chainFwd = await wheelPull(120);
  check("novel chain: last chapter shows the next volume title on the bottom edge", chainFwd.armed === "true" && chainFwd.edge === "bottom" && chainFwd.label === "Volume Three" && /Release to open Volume Three/.test(chainFwd.live ?? ""), JSON.stringify({ armed: chainFwd.armed, edge: chainFwd.edge, label: chainFwd.label }));
  await page.waitFor("Boolean(window.__nav)", 6000, "next-volume handoff");
  const navFwd = await evaluate("window.__nav");
  check("novel chain: forward pull hands off to the next volume at START", navFwd?.targetWorkId === "novel-3" && navFwd?.position === "start", JSON.stringify(navFwd));

  // 5. Real boundary: no neighbor → muted higher-resistance pill "Finished", no arm.
  await open({ workId: "novel-1", chapterIdx: 4, mode: "continuous" });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 4", 12000, "chapter 4 open (boundary)");
  await scrollToBottom();
  const boundary = await wheelPull(120);
  check("novel boundary: muted pill says Finished and never arms", boundary.muted === "true" && boundary.armed === "false" && boundary.label === "Finished" && boundary.hidden === false, JSON.stringify({ muted: boundary.muted, armed: boundary.armed, label: boundary.label, hidden: boundary.hidden }));
  check("novel boundary: aria-live announces Finished", /Finished/.test(boundary.live ?? ""), JSON.stringify(boundary.live));
  await sleep(300);
  check("novel boundary: release at Finished stays on the last chapter", (await evaluate("window.__novelHarness.state()?.chapterIdx")) === 4 && (await evaluate("window.__nav")) === null);

  // 6. `?pos=end` handoff (`initialPosition: "end"`): last readable chapter, END.
  await open({ workId: "novel-1", chapterIdx: 1, mode: "continuous", initialPosition: "end" }, { resetTop: false });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 4", 12000, "pos=end opens last chapter");
  await sleep(350);
  const handoffEnd = await stageInfo();
  check("pos=end opens the last chapter at the bottom (continuous)", handoffEnd.chapter === 4 && handoffEnd.atBottom, JSON.stringify(handoffEnd));
  await open({ workId: "novel-1", chapterIdx: 1, mode: "paginated", initialPosition: "end" }, { resetTop: false });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 4", 12000, "pos=end paginated opens last chapter");
  const handoffPaged = await stageInfo();
  check("pos=end opens the last chapter on its last page (paginated)", handoffPaged.chapter === 4 && handoffPaged.page === handoffPaged.pages - 1 && handoffPaged.pages > 1, JSON.stringify(handoffPaged));

  // 7. Paginated edge pull backward lands on the last page of the previous
  //    chapter, while an explicit `[` keyboard jump lands at the START.
  await open({ workId: "novel-1", chapterIdx: 2, mode: "paginated" });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 2 && window.__novelHarness.state()?.pageIdx === 0", 12000, "chapter 2 paginated page 0");
  const pagedPull = await wheelPull(-120);
  check("paginated wheel: backward pull arms on the start edge with Ch. 1", pagedPull.armed === "true" && pagedPull.edge === "start" && pagedPull.label === "Ch. 1", JSON.stringify({ armed: pagedPull.armed, edge: pagedPull.edge, label: pagedPull.label }));
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 1", 15000, "previous chapter after paginated pull");
  await sleep(350);
  const pagedLanding = await stageInfo();
  check("paginated pull: backward release lands on the LAST page of the previous chapter", pagedLanding.chapter === 1 && pagedLanding.page === pagedLanding.pages - 1 && pagedLanding.pages > 1, JSON.stringify(pagedLanding));
  await open({ workId: "novel-1", chapterIdx: 2, mode: "paginated" });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 2 && window.__novelHarness.state()?.pageIdx === 0", 12000, "chapter 2 paginated for keyboard");
  await pressKey("[");
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 1", 15000, "`[` previous chapter");
  await sleep(200);
  const keyLanding = await stageInfo();
  check("keyboard `[`: explicit chapter jump lands at the START (page 0)", keyLanding.chapter === 1 && keyLanding.page === 0, JSON.stringify(keyLanding));
  await pressKey("]");
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 2", 15000, "`]` next chapter");
  await sleep(200);
  const keyForward = await stageInfo();
  check("keyboard `]`: explicit chapter jump lands at the START (page 0)", keyForward.chapter === 2 && keyForward.page === 0, JSON.stringify(keyForward));

  // 8. Reduced motion: in-place crossfade pill (no travel/stretch), commit intact.
  await page.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  await open({ workId: "novel-1", chapterIdx: 2, mode: "paginated" });
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 2 && window.__novelHarness.state()?.pageIdx === 0", 12000, "chapter 2 reduced-motion");
  const reduced = await evaluate(`(async () => {
    const stage = document.querySelector(".novel-stage");
    const fire = () => stage.dispatchEvent(new WheelEvent("wheel", { deltaY: -120, deltaX: 0, bubbles: true, cancelable: true }));
    fire(); await new Promise((r) => setTimeout(r, 260));
    for (let i = 0; i < 3; i += 1) { fire(); await new Promise((r) => setTimeout(r, 130)); }
    const pill = document.querySelector(".reader-edge-pull__pill");
    const seen = { transform: pill.style.transform, transition: getComputedStyle(pill).transitionProperty };
    await new Promise((r) => setTimeout(r, 450));
    return seen;
  })()`);
  check("reduced motion: pill is pinned in place (no travel/stretch/surge)", /translate3d\(0(?:\.0+)?px, 0(?:\.0+)?px, 0(?:\.0+)?px\) scale\(1(?:\.0+)?, 1(?:\.0+)?\)/.test(reduced.transform ?? ""), reduced.transform);
  await page.waitFor("window.__novelHarness.state()?.chapterIdx === 1", 15000, "reduced-motion commit");
  check("reduced motion: threshold commit still switches chapter", (await evaluate("window.__novelHarness.state()?.chapterIdx")) === 1);
  await page.send("Emulation.setEmulatedMedia", { features: [] });
}
