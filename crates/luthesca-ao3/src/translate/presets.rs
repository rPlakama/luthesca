//! Translation provider presets and preset-aware sampling/prompt tuning.
//!
//! Hosted LLMs (Gemini, Claude, OpenAI-compatible, NanoGPT, OpenRouter,
//! OpenCode Console) use `temperature: 0.3, top_p: 0.9` and literary style
//! instructions. Dedicated local MT models (TranslateGemma, Hunyuan-MT, Tower+,
//! PLaMo via Ollama/llama.cpp, LibreTranslate) use `temperature: 0.1, top_p: 1.0`
//! and concise MT prompts.

use serde::Serialize;

use crate::consts;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineFamily {
    Inference,
    Local,
}

impl EngineFamily {
    pub fn default_chunk_chars(self) -> usize {
        match self {
            Self::Inference => consts::TRANSLATION_CHUNK_DEFAULT_INFERENCE,
            Self::Local => consts::TRANSLATION_CHUNK_DEFAULT_LOCAL,
        }
    }

    /// Preset-aware sampling parameters `(temperature, top_p)`.
    pub fn sampling_params(self) -> (f64, f64) {
        match self {
            Self::Inference => (0.3, 0.9),
            Self::Local => (0.1, 1.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    OpenAiChat,
    GoogleGenerate,
    LibreTranslate,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct TranslationPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub family: EngineFamily,
    pub protocol: Protocol,
    pub endpoint: &'static str,
    pub model_hint: &'static str,
    pub key_required: bool,
}

pub const DEFAULT_PRESET: &str = "ollama";

pub const PRESETS: &[TranslationPreset] = &[
    TranslationPreset {
        id: "gemini",
        label: "Google AI Studio (Gemini)",
        family: EngineFamily::Inference,
        protocol: Protocol::GoogleGenerate,
        endpoint: "https://generativelanguage.googleapis.com/v1beta",
        model_hint: "e.g. gemini-2.5-flash",
        key_required: true,
    },
    TranslationPreset {
        id: "claude",
        label: "Anthropic Claude",
        family: EngineFamily::Inference,
        protocol: Protocol::OpenAiChat,
        endpoint: "https://api.anthropic.com/v1",
        model_hint: "e.g. claude-3-5-haiku-latest",
        key_required: true,
    },
    TranslationPreset {
        id: "nano-gpt",
        label: "NanoGPT",
        family: EngineFamily::Inference,
        protocol: Protocol::OpenAiChat,
        endpoint: "https://nano-gpt.com/api/v1",
        model_hint: "e.g. deepseek/deepseek-v3",
        key_required: true,
    },
    TranslationPreset {
        id: "openrouter",
        label: "OpenRouter",
        family: EngineFamily::Inference,
        protocol: Protocol::OpenAiChat,
        endpoint: "https://openrouter.ai/api/v1",
        model_hint: "e.g. google/gemini-2.5-flash",
        key_required: true,
    },
    TranslationPreset {
        id: "opencode",
        label: "OpenCode Console",
        family: EngineFamily::Inference,
        protocol: Protocol::OpenAiChat,
        endpoint: "https://opencode.ai/inference/openai/v1",
        model_hint: "e.g. deepseek-v3",
        key_required: true,
    },
    TranslationPreset {
        id: "custom-openai",
        label: "Other OpenAI-compatible API",
        family: EngineFamily::Inference,
        protocol: Protocol::OpenAiChat,
        endpoint: "",
        model_hint: "model id expected by endpoint",
        key_required: false,
    },
    TranslationPreset {
        id: "ollama",
        label: "Ollama (local)",
        family: EngineFamily::Local,
        protocol: Protocol::OpenAiChat,
        endpoint: "http://127.0.0.1:11434/v1",
        model_hint: "e.g. translategemma:4b, hy-mt:7b",
        key_required: false,
    },
    TranslationPreset {
        id: "llamacpp",
        label: "llama.cpp / LM Studio / vLLM (local)",
        family: EngineFamily::Local,
        protocol: Protocol::OpenAiChat,
        endpoint: "http://127.0.0.1:8080/v1",
        model_hint: "model exposed by llama-server / vLLM",
        key_required: false,
    },
    TranslationPreset {
        id: "libretranslate",
        label: "LibreTranslate / Argos (local NMT)",
        family: EngineFamily::Local,
        protocol: Protocol::LibreTranslate,
        endpoint: "http://127.0.0.1:5000",
        model_hint: "ignored (uses installed Argos/NMT models)",
        key_required: false,
    },
    TranslationPreset {
        id: "nllb",
        label: "CTranslate2 / NLLB-200 (local NMT)",
        family: EngineFamily::Local,
        protocol: Protocol::LibreTranslate,
        endpoint: "http://127.0.0.1:5000",
        model_hint: "ignored (LibreTranslate-compatible /translate API)",
        key_required: false,
    },
];

pub fn lookup(id: &str) -> Option<&'static TranslationPreset> {
    PRESETS.iter().find(|p| p.id == id.trim())
}

pub fn by_id(id: &str) -> &'static TranslationPreset {
    lookup(id).unwrap_or_else(default_preset)
}

pub fn default_preset() -> &'static TranslationPreset {
    PRESETS
        .iter()
        .find(|p| p.id == DEFAULT_PRESET)
        .unwrap_or(&PRESETS[0])
}
