/**
 * Luthesca — Per-user AO3 Translation Settings dialog (`ao3_translate.js`).
 *
 * Manages `GET /api/v1/ao3/translation/prefs` and `PATCH /api/v1/ao3/translation/prefs`:
 * target language, "Use Admin Default" switch, provider override, endpoint,
 * model, encrypted API key, custom glossary, and "Translate author notes" toggle.
 *
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import { badge, button, clear, h } from "./ui.js";
import { ao3ErrorText } from "./ao3_session.js";

export const TRANSLATION_ENGINES = [
  {
    value: "libretranslate",
    label: "LibreTranslate / Argos (local NMT)",
    endpointPlaceholder: "http://127.0.0.1:5000",
    needsModel: false,
    modelPlaceholder: "",
    apiKeyMode: "optional",
    hint: "Uses installed Argos language pairs — no model name needed. Leave endpoint blank for http://127.0.0.1:5000.",
  },
  {
    value: "nllb",
    label: "CTranslate2 / NLLB-200 (local NMT)",
    endpointPlaceholder: "http://127.0.0.1:5000",
    needsModel: false,
    modelPlaceholder: "",
    apiKeyMode: "optional",
    hint: "Uses a LibreTranslate-compatible /translate endpoint — no model name needed.",
  },
  {
    value: "ollama",
    label: "Ollama (local)",
    endpointPlaceholder: "http://127.0.0.1:11434/v1",
    needsModel: true,
    modelPlaceholder: "e.g. translategemma:4b, hy-mt:7b",
    apiKeyMode: "none",
    hint: "Requires a local Ollama server and model name.",
  },
  {
    value: "openai_compat",
    label: "OpenAI-compatible",
    endpointPlaceholder: "https://api.openai.com/v1",
    needsModel: true,
    modelPlaceholder: "e.g. gpt-4o-mini",
    apiKeyMode: "optional",
    hint: "Any OpenAI-compatible Chat Completions endpoint.",
  },
  {
    value: "gemini",
    label: "Google Gemini",
    endpointPlaceholder: "https://generativelanguage.googleapis.com/v1beta",
    needsModel: true,
    modelPlaceholder: "e.g. gemini-2.5-flash",
    apiKeyMode: "required",
    hint: "Requires a Google AI Studio API key and model name.",
  },
  {
    value: "anthropic",
    label: "Anthropic Claude",
    endpointPlaceholder: "https://api.anthropic.com/v1",
    needsModel: true,
    modelPlaceholder: "e.g. claude-3-5-haiku-latest",
    apiKeyMode: "required",
    hint: "Requires an Anthropic API key and model name.",
  },
  {
    value: "nanogpt",
    label: "NanoGPT",
    endpointPlaceholder: "https://nano-gpt.com/api/v1",
    needsModel: true,
    modelPlaceholder: "e.g. deepseek/deepseek-v3",
    apiKeyMode: "required",
    hint: "Requires a NanoGPT API key and model name.",
  },
  {
    value: "openrouter",
    label: "OpenRouter",
    endpointPlaceholder: "https://openrouter.ai/api/v1",
    needsModel: true,
    modelPlaceholder: "e.g. google/gemini-2.5-flash",
    apiKeyMode: "required",
    hint: "Requires an OpenRouter API key and model name.",
  },
  {
    value: "opencode",
    label: "OpenCode",
    endpointPlaceholder: "https://opencode.ai/inference/openai/v1",
    needsModel: true,
    modelPlaceholder: "e.g. deepseek-v3",
    apiKeyMode: "required",
    hint: "Requires an OpenCode API key and model name.",
  },
];

export function getEngineSpec(engine) {
  const key = String(engine ?? "").trim().toLowerCase();
  const alias = {
    "custom-openai": "openai_compat",
    claude: "anthropic",
    "nano-gpt": "nanogpt",
  }[key] ?? key;
  return TRANSLATION_ENGINES.find((p) => p.value === alias) ?? null;
}

const PROVIDERS = TRANSLATION_ENGINES;

const LANGUAGES = [
  { value: "en", label: "English (en)" },
  { value: "es", label: "Spanish (es)" },
  { value: "fr", label: "French (fr)" },
  { value: "de", label: "German (de)" },
  { value: "pt-BR", label: "Portuguese — Brazil (pt-BR)" },
  { value: "it", label: "Italian (it)" },
  { value: "ja", label: "Japanese (ja)" },
  { value: "ko", label: "Korean (ko)" },
  { value: "zh-CN", label: "Chinese — Simplified (zh-CN)" },
  { value: "zh-TW", label: "Chinese — Traditional (zh-TW)" },
  { value: "ru", label: "Russian (ru)" },
  { value: "pl", label: "Polish (pl)" },
  { value: "vi", label: "Vietnamese (vi)" },
  { value: "id", label: "Indonesian (id)" },
  { value: "custom", label: "Other (custom code)…" },
];

function normalizePrefs(raw) {
  const src = raw?.prefs && typeof raw.prefs === "object" ? raw.prefs : (raw ?? {});
  return {
    targetLang: String(src.target_lang ?? src.targetLang ?? "en") || "en",
    useAdminDefault: src.use_admin_default !== undefined
      ? Boolean(src.use_admin_default)
      : (src.useAdminDefault !== undefined ? Boolean(src.useAdminDefault) : true),
    engine: String(src.engine ?? src.provider ?? "openai_compat") || "openai_compat",
    endpoint: String(src.endpoint ?? ""),
    model: String(src.model ?? ""),
    hasApiKey: Boolean(src.has_api_key ?? src.hasApiKey ?? src.api_key_set),
    glossary: formatGlossary(src.glossary),
    translateNotes: src.translate_notes !== undefined
      ? Boolean(src.translate_notes)
      : (src.translateNotes !== undefined ? Boolean(src.translateNotes) : false),
    adminDefaultSummary: src.admin_default_engine ?? raw?.admin_default_engine ?? null,
  };
}

function formatGlossary(value) {
  if (!value) return "";
  if (typeof value === "string") return value;
  if (Array.isArray(value)) {
    return value.map((row) => {
      if (typeof row === "string") return row;
      const from = row?.source ?? row?.from ?? row?.term ?? "";
      const to = row?.target ?? row?.to ?? row?.translation ?? "";
      return from && to ? `${from} => ${to}` : "";
    }).filter(Boolean).join("\n");
  }
  if (typeof value === "object") {
    return Object.entries(value)
      .filter(([k, v]) => k && v)
      .map(([k, v]) => `${k} => ${v}`)
      .join("\n");
  }
  return "";
}

function parseGlossary(text) {
  const out = {};
  for (const line of String(text ?? "").split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const sep = trimmed.includes("=>") ? "=>" : (trimmed.includes("=") ? "=" : (trimmed.includes(":") ? ":" : null));
    if (!sep) continue;
    const idx = trimmed.indexOf(sep);
    const from = trimmed.slice(0, idx).trim();
    const to = trimmed.slice(idx + sep.length).trim();
    if (from && to) out[from] = to;
  }
  return out;
}

function switchRow({ id, label, hint, checked }) {
  const input = h("input", {
    class: "ao3-switch__input",
    id,
    type: "checkbox",
    attrs: { role: "switch" },
  });
  input.checked = Boolean(checked);
  const track = h("span", { class: "ao3-switch__track", attrs: { "aria-hidden": "true" } },
    h("span", { class: "ao3-switch__thumb" }),
  );
  const row = h("label", { class: "ao3-switch", attrs: { for: id } },
    h("span", { class: "ao3-switch__text" },
      h("span", { class: "ao3-switch__label", text: label }),
      hint ? h("span", { class: "ao3-switch__hint", text: hint }) : null,
    ),
    h("span", { class: "ao3-switch__control" }, input, track),
  );
  return { row, input };
}

/**
 * Opens the per-user AO3 Translation Settings modal `<dialog>`.
 * Calls `onSaved(prefs)` after a successful `PATCH`.
 */
export function openTranslateSettingsDialog(ctx, { onSaved } = {}) {
  const dialog = h("dialog", {
    class: "dialog ao3-dialog ao3-dialog--wide",
    attrs: { "aria-labelledby": "ao3-translate-title" },
  });
  const body = h("div", { class: "dialog__body stack" },
    h("p", { class: "muted", text: "Loading translation settings…" }),
  );
  const actions = h("div", { class: "dialog__actions" });

  const close = () => {
    if (dialog.open) dialog.close();
    dialog.remove();
  };

  dialog.append(
    h("div", { class: "dialog__header" },
      h("h2", { class: "dialog__heading", id: "ao3-translate-title", text: "Translation settings" }),
    ),
    body,
    actions,
  );
  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    close();
  });
  document.body.append(dialog);
  dialog.showModal();

  void loadPrefs();

  async function loadPrefs() {
    let prefs;
    try {
      const raw = await api.ao3.translation.getPrefs({ signal: ctx.signal });
      prefs = normalizePrefs(raw);
    } catch (error) {
      if (error?.name === "AbortError") return;
      clear(body);
      clear(actions);
      body.append(h("p", { class: "form-error", attrs: { role: "alert" }, text: ao3ErrorText(error) }));
      actions.append(
        button("Close", { variant: "text", onClick: close }),
        button("Retry", { variant: "tonal", icon: "refresh", onClick: () => loadPrefs() }),
      );
      return;
    }

    clear(body);
    clear(actions);

    const knownLang = LANGUAGES.some((l) => l.value !== "custom" && l.value.toLowerCase() === prefs.targetLang.toLowerCase());
    const langSelect = h("select", { class: "select-field", id: "ao3-tr-lang" });
    for (const lang of LANGUAGES) {
      const opt = h("option", { value: lang.value, text: lang.label });
      if ((knownLang && lang.value.toLowerCase() === prefs.targetLang.toLowerCase()) || (!knownLang && lang.value === "custom")) {
        opt.selected = true;
      }
      langSelect.append(opt);
    }
    const customLangInput = h("input", {
      class: "text-field",
      id: "ao3-tr-lang-custom",
      type: "text",
      attrs: { placeholder: "BCP-47 code, e.g. nl, sv, uk" },
    });
    customLangInput.value = knownLang ? "" : prefs.targetLang;
    const customLangWrap = h("div", { class: "field" },
      h("label", { class: "field__label", attrs: { for: "ao3-tr-lang-custom" }, text: "Custom language code" }),
      customLangInput,
    );
    customLangWrap.hidden = knownLang;
    langSelect.addEventListener("change", () => {
      customLangWrap.hidden = langSelect.value !== "custom";
    });

    const useDefault = switchRow({
      id: "ao3-tr-use-default",
      label: "Use admin default engine",
      hint: prefs.adminDefaultSummary
        ? `Server default: ${prefs.adminDefaultSummary}. Turn off to use your own provider and API key.`
        : "Use the translation engine configured by the server administrator.",
      checked: prefs.useAdminDefault,
    });

    const providerSelect = h("select", { class: "select-field", id: "ao3-tr-provider" });
    const initialSpec = getEngineSpec(prefs.engine) ?? PROVIDERS[0];
    for (const p of PROVIDERS) {
      const opt = h("option", { value: p.value, text: p.label });
      if (p.value === initialSpec.value) opt.selected = true;
      providerSelect.append(opt);
    }

    const endpointInput = h("input", {
      class: "text-field",
      id: "ao3-tr-endpoint",
      type: "url",
      attrs: { placeholder: initialSpec.endpointPlaceholder },
    });
    endpointInput.value = prefs.endpoint;

    const modelInput = h("input", {
      class: "text-field",
      id: "ao3-tr-model",
      type: "text",
      attrs: { placeholder: initialSpec.modelPlaceholder || "Model name" },
    });
    modelInput.value = prefs.model;

    const apiKeyInput = h("input", {
      class: "text-field",
      id: "ao3-tr-apikey",
      type: "password",
      attrs: {
        autocomplete: "off",
        placeholder: prefs.hasApiKey ? "Saved (leave blank to keep existing key)" : "Enter provider API key",
      },
    });
    const clearKeyInput = h("input", { id: "ao3-tr-clear-key", type: "checkbox" });
    const clearKeyRow = h("label", { class: "ao3-checkbox-row", attrs: { for: "ao3-tr-clear-key" } },
      clearKeyInput,
      h("span", { text: "Clear saved API key" }),
    );
    clearKeyRow.hidden = !prefs.hasApiKey;

    const modelFieldWrap = h("div", { class: "field" },
      h("label", { class: "field__label", attrs: { for: "ao3-tr-model" }, text: "Model" }),
      modelInput,
    );
    const apiKeyLabel = h("label", { class: "field__label", attrs: { for: "ao3-tr-apikey" }, text: "API key (encrypted at rest)" });
    const apiKeyFieldWrap = h("div", { class: "field" },
      h("div", { class: "ao3-row-between" },
        apiKeyLabel,
        prefs.hasApiKey ? badge("Configured", "ok") : null,
      ),
      apiKeyInput,
      clearKeyRow,
    );
    const engineHint = h("p", { class: "field__hint" });

    const syncProviderFields = () => {
      const spec = getEngineSpec(providerSelect.value) ?? PROVIDERS[0];
      endpointInput.placeholder = spec.endpointPlaceholder;
      modelFieldWrap.hidden = !spec.needsModel;
      if (spec.needsModel) modelInput.placeholder = spec.modelPlaceholder || "Model name";
      apiKeyFieldWrap.hidden = spec.apiKeyMode === "none";
      apiKeyLabel.textContent = spec.apiKeyMode === "optional"
        ? "API key (optional, encrypted at rest)"
        : "API key (encrypted at rest)";
      engineHint.textContent = spec.hint || "";
    };
    syncProviderFields();
    providerSelect.addEventListener("change", syncProviderFields);

    const overrideSection = h("div", { class: "ao3-override-box stack" },
      h("div", { class: "ao3-form-grid" },
        h("div", { class: "field" },
          h("label", { class: "field__label", attrs: { for: "ao3-tr-provider" }, text: "Provider override" }),
          providerSelect,
        ),
        modelFieldWrap,
      ),
      engineHint,
      h("div", { class: "field" },
        h("label", { class: "field__label", attrs: { for: "ao3-tr-endpoint" }, text: "Endpoint URL (optional — uses preset default)" }),
        endpointInput,
      ),
      apiKeyFieldWrap,
    );

    const syncOverrideVisibility = () => {
      overrideSection.hidden = useDefault.input.checked;
    };
    syncOverrideVisibility();
    useDefault.input.addEventListener("change", syncOverrideVisibility);

    const glossaryInput = h("textarea", {
      class: "textarea-field ao3-mono",
      id: "ao3-tr-glossary",
      attrs: {
        rows: "4",
        placeholder: "One term per line:\nOriginal Term => Translated Term",
      },
    });
    glossaryInput.value = prefs.glossary;

    const translateNotes = switchRow({
      id: "ao3-tr-notes",
      label: "Translate author notes",
      hint: "Also translate chapter summaries and beginning/end author notes.",
      checked: prefs.translateNotes,
    });

    const errorBox = h("p", { class: "form-error", attrs: { role: "alert" }, hidden: true });

    body.append(
      h("div", { class: "ao3-form-grid" },
        h("div", { class: "field" },
          h("label", { class: "field__label", attrs: { for: "ao3-tr-lang" }, text: "Target language" }),
          langSelect,
        ),
        customLangWrap,
      ),
      useDefault.row,
      overrideSection,
      h("div", { class: "field" },
        h("label", { class: "field__label", attrs: { for: "ao3-tr-glossary" }, text: "Custom glossary (optional)" }),
        glossaryInput,
        h("p", { class: "field__hint", text: "Keep character names or fandom terminology consistent across chunks." }),
      ),
      translateNotes.row,
      errorBox,
    );

    const saveBtn = button("Save settings", {
      variant: "filled",
      icon: "check",
      onClick: async () => {
        errorBox.hidden = true;
        const targetLang = langSelect.value === "custom"
          ? String(customLangInput.value ?? "").trim()
          : langSelect.value;
        if (!targetLang) {
          errorBox.textContent = "Choose or enter a target language code.";
          errorBox.hidden = false;
          customLangInput.focus();
          return;
        }
        const payload = {
          target_lang: targetLang,
          use_admin_default: useDefault.input.checked,
          translate_notes: translateNotes.input.checked,
          glossary: parseGlossary(glossaryInput.value),
        };
        if (!useDefault.input.checked) {
          const spec = getEngineSpec(providerSelect.value);
          payload.engine = providerSelect.value;
          payload.endpoint = String(endpointInput.value ?? "").trim();
          payload.model = spec?.needsModel ? String(modelInput.value ?? "").trim() : "";
          const newKey = String(apiKeyInput.value ?? "").trim();
          if (newKey) payload.api_key = newKey;
          else if (clearKeyInput.checked) payload.clear_api_key = true;
        }

        saveBtn.disabled = true;
        try {
          const saved = await api.ao3.translation.patchPrefs(payload);
          ctx.shell.notify("Translation settings saved");
          onSaved?.(normalizePrefs(saved));
          close();
        } catch (error) {
          errorBox.textContent = ao3ErrorText(error);
          errorBox.hidden = false;
        } finally {
          saveBtn.disabled = false;
        }
      },
    });

    actions.append(
      button("Cancel", { variant: "text", onClick: close }),
      saveBtn,
    );
  }
}

/**
 * Opens an M3 Basic Dialog letting the user choose between translating the
 * full work or just the first chapter in the background.
 */
export function openTranslateWorkDialog({ workTitle, chapterCount = 1, onChoose } = {}) {
  const dialog = h("dialog", {
    class: "dialog ao3-dialog",
    attrs: { "aria-labelledby": "tr-scope-title" },
  });
  const close = () => {
    if (dialog.open) dialog.close();
    dialog.remove();
  };
  const count = Math.max(1, Number(chapterCount) || 1);
  const countText = `${count} ${count === 1 ? "chapter" : "chapters"}`;

  dialog.append(
    h("div", { class: "dialog__header" },
      h("h2", { class: "dialog__heading", id: "tr-scope-title", text: "Translate work" }),
    ),
    h("div", { class: "dialog__body stack" },
      h("p", {
        class: "muted",
        text: `Choose how much of “${workTitle || "this work"}” (${countText}) to translate in the background. Title and summary are translated automatically.`,
      }),
    ),
    h("div", { class: "dialog__actions" },
      button("Cancel", { variant: "text", onClick: close }),
      button("Just First Chapter", {
        variant: "tonal",
        icon: "book",
        onClick: () => {
          close();
          onChoose?.("first_chapter");
        },
      }),
      button("Full Work", {
        variant: "filled",
        icon: "translate",
        onClick: () => {
          close();
          onChoose?.("full_work");
        },
      }),
    ),
  );
  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    close();
  });
  document.body.append(dialog);
  dialog.showModal();
}

/**
 * Shared split-button menu items for translating a work (used by both AO3
 * work detail and local library work detail).
 */
export function buildTranslateMenuItems({
  workTitle,
  chapterCount = 1,
  translatedChapters = [],
  isTranslated = false,
  isRunning = false,
  onStartScope,
  onCancel,
  onSettings,
} = {}) {
  const items = [];
  const total = Math.max(1, Number(chapterCount) || 1);
  const doneCount = Array.isArray(translatedChapters) ? translatedChapters.length : 0;
  const isFull = isTranslated && doneCount >= total;
  const isPartial = isTranslated && doneCount < total;

  if (isRunning) {
    items.push({
      value: "cancel-translate",
      label: "Cancel translation",
      icon: "close",
      destructive: true,
      onSelect: () => onCancel?.(),
    });
  } else if (!isTranslated) {
    items.push({
      value: "translate",
      label: "Translate work…",
      icon: "translate",
      onSelect: () => openTranslateWorkDialog({
        workTitle,
        chapterCount: total,
        onChoose: (scope) => onStartScope?.(scope),
      }),
    });
  } else if (isPartial) {
    const remaining = Math.max(1, total - doneCount);
    items.push(
      {
        value: "translate-rest",
        label: "Translate the rest",
        icon: "translate",
        trailing: `${remaining} left`,
        onSelect: () => onStartScope?.("remaining"),
      },
      {
        value: "retranslate-all",
        label: "Re-translate all",
        icon: "refresh",
        onSelect: () => onStartScope?.("retranslate_all"),
      },
    );
  } else if (isFull) {
    items.push({
      value: "retranslate-all",
      label: "Re-translate all",
      icon: "refresh",
      onSelect: () => onStartScope?.("retranslate_all"),
    });
  }

  items.push({
    value: "translate-settings",
    label: "Translation settings…",
    icon: "settings",
    onSelect: () => onSettings?.(),
  });
  return items;
}

export default openTranslateSettingsDialog;
