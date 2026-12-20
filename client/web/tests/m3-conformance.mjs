/**
 * F2 fix wave — M3 component conformance assertions for the component gallery.
 *
 * Split out of components-audit.mjs to respect the repo's < 800 LOC per-file
 * modularity gate. Covers: state layers, 48dp pointer targets, plain
 * tooltips, menu width, chips, snackbar shape/persist, toolbar metrics,
 * dialog scrim/elevation, the bottom-sheet 640dp/56dp rule + 48dp handle and
 * the linear-progress edge inset.
 *
 * Usage (from components-audit.mjs):
 *   await runM3Conformance({ page, check, sleep, desktop });
 */
/* M3 component conformance (F2 fix wave) — state layers, 48dp hit targets,
   tooltips, menu width, chip metrics, snackbar shape/persist, toolbar metrics,
   sheet 640/56 responsive rule, scrim + elevation levels, progress inset. */
export async function runM3Conformance({ page, check, sleep, desktop }) {
  // --- state layers (U3-14): filled button keeps its fill on hover ---------
  const stateRest = await page.evaluate(`(() => {
    const style = (selector) => getComputedStyle(document.querySelector(selector)).backgroundColor;
    return { filled: style("#btn-sheet-open"), icon: style("#toolbar-docked .icon-button") };
  })()`);
  await page.hover("#btn-sheet-open");
  const filledHover = await page.evaluate(`getComputedStyle(document.querySelector("#btn-sheet-open")).backgroundColor`);
  await page.hover("#toolbar-docked .icon-button");
  const iconHover = await page.evaluate(`getComputedStyle(document.querySelector("#toolbar-docked .icon-button")).backgroundColor`);
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 4, y: 4, button: "none" });
  await sleep(240);
  check("state layers: filled button keeps its fill on hover", filledHover !== stateRest.filled && !/rgba\(0, 0, 0, 0\)/.test(filledHover), `${stateRest.filled} → ${filledHover}`);
  check("state layers: icon-button hover paints an 8% content layer", iconHover !== stateRest.icon && !/rgba\(0, 0, 0, 0\)/.test(iconHover), `${stateRest.icon} → ${iconHover}`);

  // --- tooltips (M3-CO25/A06, U4-01/U6-15) --------------------------------
  await page.hover('#toolbar-docked .icon-button[aria-label="Previous chapter"]');
  await page.waitFor(`(() => {
    const node = document.querySelector('[role="tooltip"]');
    return Boolean(node && node.textContent.trim() && getComputedStyle(node).opacity !== "0");
  })()`, 4000, "tooltip appears on hover");
  const tooltip = await page.evaluate(`(() => {
    const node = document.querySelector('[role="tooltip"]');
    const target = document.querySelector('#toolbar-docked .icon-button[aria-label="Previous chapter"]');
    const rect = node.getBoundingClientRect();
    return {
      text: node.textContent.trim(),
      height: Math.round(rect.height),
      paddingInline: getComputedStyle(node).paddingInlineStart,
      gap: Math.round(target.getBoundingClientRect().top - rect.bottom),
      describedBy: target.getAttribute("aria-describedby"),
      background: getComputedStyle(node).backgroundColor,
    };
  })()`);
  check("M3 tooltip: role=tooltip + aria-describedby on hover", tooltip.text === "Previous chapter" && tooltip.describedBy === "luthesca-m3-tooltip", JSON.stringify({ text: tooltip.text, describedBy: tooltip.describedBy }));
  check("M3 tooltip metrics: 24dp high, 8dp padding, 4dp gap", tooltip.height >= 24 && tooltip.paddingInline === "8px" && tooltip.gap === 4, `${tooltip.height}px · ${tooltip.paddingInline} · gap ${tooltip.gap}`);
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 4, y: 4, button: "none" });
  await page.waitFor(`(() => { const node = document.querySelector('[role="tooltip"]'); return !node || getComputedStyle(node).opacity === "0"; })()`, 2600, "tooltip hides 1.5s after leave");
  await page.evaluate(`document.querySelector('#toolbar-docked .icon-button[aria-label="Previous chapter"]').focus()`);
  await sleep(180);
  const focusTooltip = await page.evaluate(`(() => {
    const node = document.querySelector('[role="tooltip"]');
    return Boolean(node) && getComputedStyle(node).opacity !== "0" && node.textContent.trim();
  })()`);
  check("M3 tooltip shows on keyboard focus (M3-A06)", focusTooltip === "Previous chapter", String(focusTooltip));
  await page.evaluate("document.activeElement.blur()");
  await sleep(220);

  // --- 48dp targets (M3-A01/E06, U4-02/U6-02) -----------------------------
  // The transparent ::before hit-area box is measured from the pseudo-element
  // used size (visual controls stay 40dp/32dp, targets are padded to 48dp).
  const targetBoxes = await page.evaluate(`(() => {
    const target = (selector) => {
      const style = getComputedStyle(document.querySelector(selector), "::before");
      return { width: Math.round(parseFloat(style.width) || 0), height: Math.round(parseFloat(style.height) || 0) };
    };
    return {
      iconButton: target("#tooltips .icon-button"),
      chip: target(".filter-chip"),
      button: target("#btn-sheet-open"),
      splitXsMain: target('.split-button[data-size="xs"] .split-button__main'),
      splitXsTrigger: target('.split-button[data-size="xs"] .split-button__trigger'),
    };
  })()`);
  const targetOk = Object.values(targetBoxes).every((box) => box.width >= 48 && box.height >= 48);
  check("48dp target boxes: icon button, chip, button, split XS halves", targetOk, JSON.stringify(targetBoxes));
  const iconHit = await page.evaluate(`(() => {
    const element = document.querySelector("#tooltips .icon-button");
    element.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    const rect = element.getBoundingClientRect();
    const cx = Math.round(rect.left + rect.width / 2);
    const cy = Math.round(rect.top + rect.height / 2);
    const owns = (x, y) => { const node = document.elementFromPoint(x, y); return Boolean(node && (node === element || element.contains(node))); };
    return {
      above: owns(cx, Math.round(rect.top) - 3), below: owns(cx, Math.round(rect.bottom) + 3),
      left: owns(Math.round(rect.left) - 3, cy), right: owns(Math.round(rect.right) + 3, cy),
    };
  })()`);
  check("48dp hit-area expansion is hit-testable around the 40dp icon button", Object.values(iconHit).every(Boolean), JSON.stringify(iconHit));

  // --- U6-10: dialog focus restore through a menu-item invoker -------------
  await page.click("#btn-menu-actions");
  await page.waitFor("__audit.activeItem()?.role === 'menuitem'", 4000);
  await page.evaluate(`(() => {
    __luthescaComponents.openDialog(document.getElementById("dialog-demo"));
    __luthescaComponents.closeMenu();
    return true;
  })()`);
  await sleep(200);
  await page.pressKey("Escape");
  await sleep(220);
  const invokerRestore = await page.evaluate(`(() => ({
    focus: document.activeElement?.id ?? null,
    dialogOpen: document.getElementById("dialog-demo").open,
  }))()`);
  check("U6-10: dialog opened from a menu item restores focus to the popover trigger", invokerRestore.dialogOpen === false && invokerRestore.focus === "btn-menu-actions", JSON.stringify(invokerRestore));

  // --- menus (M3-CO14) ----------------------------------------------------
  await page.click("#btn-menu-actions");
  await page.waitFor("__audit.activeItem()?.role === 'menuitem'", 4000);
  const menuMetrics = await page.evaluate(`(() => {
    const menu = document.getElementById("menu-actions");
    return { width: Math.round(menu.getBoundingClientRect().width), maxInlineSize: getComputedStyle(menu).maxInlineSize };
  })()`);
  check("M3 menu container max width ≤280dp", menuMetrics.width <= 280 && parseFloat(menuMetrics.maxInlineSize) <= 280, JSON.stringify(menuMetrics));
  await page.pressKey("Escape");
  await sleep(150);

  // --- chips (M3-CO10, U2-5/U4-16) ----------------------------------------
  const chips = await page.evaluate(`(() => {
    const chip = document.querySelector('.filter-chip[aria-pressed="false"]');
    const style = getComputedStyle(chip);
    const probe = document.createElement("span");
    probe.style.color = "var(--md-sys-color-outline)";
    probe.style.display = "none";
    document.body.append(probe);
    const outline = getComputedStyle(probe).color;
    probe.remove();
    const check = document.querySelector('.filter-chip[aria-pressed="true"] .filter-chip__check');
    return {
      height: Math.round(chip.getBoundingClientRect().height),
      borderColor: style.borderTopColor,
      outlineToken: outline,
      checkSize: check ? getComputedStyle(check).width : null,
    };
  })()`);
  check("M3 chips: 32dp exact height, outline boundary role, 18dp check cue", chips.height === 32 && chips.borderColor === chips.outlineToken && chips.checkSize === "18px", JSON.stringify(chips));

  // --- snackbar (M3-CO22/A07, U4-07/U6-07) --------------------------------
  await page.evaluate(`(__luthescaComponents.showSnackbar({ message: "Persist probe", actionLabel: "Undo", duration: 150 }), true)`);
  await page.waitFor("document.querySelector('.snackbar__action') !== null", 4000, "actionable snackbar appears");
  const snackbar = await page.evaluate(`(() => {
    const bar = document.querySelector(".snackbar");
    const action = bar.querySelector(".snackbar__action");
    const rect = action.getBoundingClientRect();
    const target = getComputedStyle(action, "::before").height;
    return { radius: getComputedStyle(bar).borderTopLeftRadius, actionHitHeight: Math.round(parseFloat(target) || 0), actionHeight: Math.round(rect.height) };
  })()`);
  await sleep(700);
  const snackbarPersisted = await page.evaluate(`Boolean(document.querySelector(".snackbar .snackbar__action"))`);
  check("M3 snackbar: 4dp radius + actionable snackbars persist past duration", snackbar.radius === "4px" && snackbarPersisted, `${snackbar.radius} · persisted=${snackbarPersisted}`);
  check("snackbar action has a 48dp target", snackbar.actionHitHeight >= 48, JSON.stringify(snackbar));
  await page.click(".snackbar__action");
  await sleep(320);
  check("actionable snackbar dismisses after its action is used", await page.evaluate("document.querySelector('.snackbar') === null"));

  // --- toolbars (M3-CO20, U3-17) -----------------------------------------
  const toolbars = await page.evaluate(`(() => {
    const docked = document.getElementById("toolbar-docked");
    const floating = document.getElementById("toolbar-floating");
    return {
      dockedHeight: Math.round(docked.getBoundingClientRect().height),
      dockedPadding: getComputedStyle(docked).paddingInlineStart,
      floatingHeight: Math.round(floating.getBoundingClientRect().height),
      floatingPadding: getComputedStyle(floating).paddingInlineStart,
      floatingRole: floating.getAttribute("role"),
    };
  })()`);
  check("M3 toolbars: docked 64dp/16dp, floating 64dp/16dp + role=toolbar", toolbars.dockedHeight === 64 && toolbars.dockedPadding === "16px" && toolbars.floatingHeight === 64 && toolbars.floatingPadding === "16px" && toolbars.floatingRole === "toolbar", JSON.stringify(toolbars));

  // --- dialog scrim + elevation (U3-17/U3-18/U4-18) -----------------------
  await page.click("#btn-dialog-open");
  await sleep(260);
  const dialog = await page.evaluate(`(() => {
    const node = document.getElementById("dialog-demo");
    const probe = document.createElement("div");
    probe.style.display = "none";
    document.body.append(probe);
    probe.style.boxShadow = "var(--md-sys-elevation-3)";
    const level3 = getComputedStyle(probe).boxShadow;
    probe.remove();
    return {
      backdrop: getComputedStyle(node, "::backdrop").backgroundColor,
      elevation3: getComputedStyle(node).boxShadow === level3,
    };
  })()`);
  check("dialog scrim is 32% via the scrim role (M3-CO11)", String(dialog.backdrop).includes("0.32"), dialog.backdrop);
  check("dialog rests at elevation level 3 (M3-E02/U3-17)", dialog.elevation3 === true);
  await page.pressKey("Escape");
  await sleep(200);

  // --- bottom sheet responsive rule + handle (M3-CO12, U4-11) -------------
  await page.setViewport(700, 900, false);
  await page.click("#btn-sheet-open");
  await sleep(300);
  const sheet = await page.evaluate(`(() => {
    const node = document.getElementById("sheet-toc");
    const rect = node.getBoundingClientRect();
    const handle = node.querySelector(".sheet__handle");
    const handleRect = handle.getBoundingClientRect();
    return {
      width: Math.round(rect.width),
      left: Math.round(rect.left),
      right: Math.round(rect.right),
      viewportWidth: document.documentElement.clientWidth,
      handleTag: handle.tagName,
      handleRole: handle.getAttribute("role"),
      handleFocusable: handle.tabIndex === 0,
      handleTextWidth: Math.round(handleRect.width),
      handleTextHeight: Math.round(handleRect.height),
    };
  })()`);
  check("bottom sheet ≤640dp with ≥56dp side margins above 640dp (M3-CO12)", sheet.width <= 640 && sheet.left >= 55 && sheet.viewportWidth - sheet.right >= 55, JSON.stringify({ width: sheet.width, left: sheet.left, rightGap: sheet.viewportWidth - sheet.right }));
  check("sheet drag handle is a focusable 48dp role=button", sheet.handleTag === "BUTTON" && sheet.handleRole === "button" && sheet.handleFocusable && sheet.handleTextHeight >= 48, JSON.stringify(sheet));
  await page.pressKey("Escape");
  await sleep(200);
  await page.setViewport(desktop.width, desktop.height, false);
  await sleep(150);

  // --- progress edge inset (M3-CO21) -------------------------------------
  const progress = await page.evaluate(`(() => {
    const linear = document.getElementById("p-linear");
    const stop = linear.querySelector(".progress-linear__stop");
    return {
      padding: getComputedStyle(linear).paddingInlineStart,
      stopInset: Math.round((linear.getBoundingClientRect().right - stop.getBoundingClientRect().right) * 10) / 10,
    };
  })()`);
  check("linear progress is inset 4dp from the container edge (M3-CO21)", progress.padding === "4px" && Math.abs(progress.stopInset - 4) <= 1, JSON.stringify(progress));
}


