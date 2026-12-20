//! Translation provider HTTP adapters (OpenAI Chat, Google Gemini, LibreTranslate)
//! with preset-aware sampling, 429/5xx exponential backoff with jitter, content
//! refusal detection, and cookie-free egress.

use std::time::{Duration, Instant};

use rand::Rng as _;
use serde::Serialize;
use serde_json::{Value, json};

use crate::consts;
use crate::crypto::SecretString;
use crate::error::{Ao3Error, Result};
use crate::parser::parse::{SpaceMode, percent_encode};

use super::html;
use super::languages::Language;
use super::prefs::{ResolvedTranslationPrefs, parse_endpoint};
use super::presets::{EngineFamily, Protocol, lookup as lookup_preset};
use super::prompt::{self, WorkMetadataContext};

/// Result of probing a translation engine endpoint from Admin settings.
#[derive(Debug, Clone, Serialize)]
pub struct TranslationProbe {
    pub reachable: bool,
    pub url: String,
    pub detail: Option<String>,
    pub latency_ms: u64,
    pub error: Option<String>,
}

/// Probes connectivity to a configured translation engine (e.g. LibreTranslate
/// `GET /languages` or OpenAI/Google `GET /models`) using the same SSRF rules.
pub async fn probe_translation_engine(
    engine_id: &str,
    raw_endpoint: Option<&str>,
    api_key: Option<&str>,
    allow_remote: bool,
) -> TranslationProbe {
    let engine_id = engine_id.trim();
    if engine_id.is_empty() || engine_id == "none" {
        return TranslationProbe {
            reachable: false,
            url: String::new(),
            detail: None,
            latency_ms: 0,
            error: Some("Select a translation engine first.".into()),
        };
    }
    let Some(preset) = lookup_preset(engine_id) else {
        return TranslationProbe {
            reachable: false,
            url: String::new(),
            detail: None,
            latency_ms: 0,
            error: Some(format!("Unknown translation engine: {engine_id}")),
        };
    };

    let candidate = raw_endpoint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(preset.endpoint);

    let endpoint = match parse_endpoint(
        candidate,
        allow_remote,
        preset.family == EngineFamily::Local,
    ) {
        Ok(ep) => ep,
        Err(err) => {
            return TranslationProbe {
                reachable: false,
                url: candidate.to_string(),
                detail: None,
                latency_ms: 0,
                error: Some(err.to_string()),
            };
        }
    };

    let probe_url = match preset.protocol {
        Protocol::LibreTranslate => format!("{endpoint}/languages"),
        Protocol::OpenAiChat | Protocol::GoogleGenerate => format!("{endpoint}/models"),
    };

    let client = match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            return TranslationProbe {
                reachable: false,
                url: endpoint,
                detail: None,
                latency_ms: 0,
                error: Some(format!("build http client: {err}")),
            };
        }
    };

    let mut req = client
        .get(&probe_url)
        .header(reqwest::header::ACCEPT, "application/json");
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        req = match preset.protocol {
            Protocol::GoogleGenerate => req.header("x-goog-api-key", key),
            Protocol::OpenAiChat => req.bearer_auth(key),
            Protocol::LibreTranslate => req,
        };
    }

    let started = Instant::now();
    let resp = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            return TranslationProbe {
                reachable: false,
                url: endpoint,
                detail: None,
                latency_ms,
                error: Some(format!("Could not reach translation engine: {err}")),
            };
        }
    };
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();

    if preset.protocol == Protocol::LibreTranslate {
        if !(200..300).contains(&status) {
            return TranslationProbe {
                reachable: false,
                url: endpoint,
                detail: None,
                latency_ms,
                error: Some(format!("LibreTranslate returned HTTP {status}")),
            };
        }
        let detail = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .map(|arr| {
                let codes: Vec<String> = arr
                    .iter()
                    .filter_map(|item| item.get("code").and_then(Value::as_str).map(str::to_string))
                    .collect();
                if codes.is_empty() {
                    format!("{} languages", arr.len())
                } else if codes.len() <= 8 {
                    format!("{} languages: {}", codes.len(), codes.join(", "))
                } else {
                    format!("{} languages ({}, …)", codes.len(), codes[..6].join(", "))
                }
            });
        return TranslationProbe {
            reachable: true,
            url: endpoint,
            detail,
            latency_ms,
            error: None,
        };
    }

    if (200..300).contains(&status) {
        return TranslationProbe {
            reachable: true,
            url: endpoint,
            detail: Some(format!("HTTP {status}")),
            latency_ms,
            error: None,
        };
    }
    if status == 401 || status == 403 {
        return TranslationProbe {
            reachable: true,
            url: endpoint,
            detail: Some(format!("HTTP {status} (check API key)")),
            latency_ms,
            error: None,
        };
    }
    TranslationProbe {
        reachable: false,
        url: endpoint,
        detail: None,
        latency_ms,
        error: Some(format!("Provider returned HTTP {status}")),
    }
}

pub struct BatchRequest<'a> {
    pub source_hint: Option<&'a str>,
    pub target: &'a Language,
    pub blocks: &'a [String],
    pub nonce: &'a str,
    pub prev_context: Option<&'a str>,
    pub work_meta: Option<&'a WorkMetadataContext>,
    pub glossary: &'a [(String, String)],
    pub strict: bool,
}

/// Cookie-free translation engine wrapping the configured provider.
pub struct TranslationEngine {
    http: reqwest::Client,
    protocol: Protocol,
    family: EngineFamily,
    endpoint: String,
    model: String,
    api_key: Option<SecretString>,
}

impl TranslationEngine {
    pub fn from_prefs(prefs: &ResolvedTranslationPrefs, allow_remote: bool) -> Result<Self> {
        prefs.validate(allow_remote)?;
        let http = reqwest::Client::builder()
            .connect_timeout(consts::CONNECT_TIMEOUT)
            .timeout(consts::TRANSLATION_REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| Ao3Error::TranslationUnavailable(format!("build http client: {e}")))?;
        Ok(Self {
            http,
            protocol: prefs.preset.protocol,
            family: prefs.preset.family,
            endpoint: prefs.endpoint.trim_end_matches('/').to_string(),
            model: prefs.model.trim().to_string(),
            api_key: prefs.api_key.clone(),
        })
    }

    pub fn family(&self) -> EngineFamily {
        self.family
    }

    pub fn protocol(&self) -> Protocol {
        self.protocol
    }

    /// Translates one batch with automatic 429/5xx exponential backoff + jitter.
    pub async fn translate_batch(&self, req: &BatchRequest<'_>) -> Result<Vec<String>> {
        let mut attempt = 0usize;
        loop {
            let outcome = match self.protocol {
                Protocol::OpenAiChat => self.translate_openai(req).await,
                Protocol::GoogleGenerate => self.translate_google(req).await,
                Protocol::LibreTranslate => self.translate_libre(req).await,
            };
            match outcome {
                Ok(segments) => return Ok(segments),
                Err((err, retryable))
                    if retryable && attempt < consts::TRANSLATION_MAX_RETRIES_TRANSIENT =>
                {
                    attempt += 1;
                    let base_ms = 500u64.saturating_mul(1u64 << attempt.min(5));
                    let jitter_ms = rand::rng().random_range(0..=base_ms / 2);
                    tokio::time::sleep(Duration::from_millis(base_ms + jitter_ms)).await;
                    let _ = err;
                }
                Err((err, _)) => return Err(err),
            }
        }
    }

    async fn translate_openai(
        &self,
        req: &BatchRequest<'_>,
    ) -> std::result::Result<Vec<String>, (Ao3Error, bool)> {
        let prompt = prompt::build(
            self.family,
            req.source_hint,
            req.target,
            req.blocks,
            req.nonce,
            req.prev_context,
            req.work_meta,
            req.glossary,
            req.strict,
        );
        let (temperature, top_p) = self.family.sampling_params();
        let body = json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": prompt.system},
                {"role": "user", "content": prompt.user},
            ],
            "temperature": temperature,
            "top_p": top_p,
            "max_tokens": max_output_tokens(req),
            "stream": false,
        });

        let mut builder = self
            .http
            .post(endpoint_path(&self.endpoint, "chat/completions"))
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&body);
        if let Some(key) = &self.api_key {
            builder = builder.bearer_auth(key.expose());
        }
        let response = builder.send().await.map_err(|e| {
            (
                Ao3Error::TranslationUnavailable(format!("provider request failed: {e}")),
                true,
            )
        })?;
        let status = response.status().as_u16();
        let text = read_capped(response).await.map_err(|e| (e, false))?;
        if !(200..300).contains(&status) {
            let retryable = status == 429 || status >= 500;
            return Err((
                Ao3Error::TranslationFailed(provider_error_message(
                    &text,
                    status,
                    self.api_key.as_ref(),
                )),
                retryable,
            ));
        }
        let value: Value = serde_json::from_str(&text).map_err(|_| {
            (
                Ao3Error::TranslationFailed("provider returned invalid JSON".into()),
                false,
            )
        })?;
        let content =
            extract_openai_content(&value, self.api_key.as_ref()).map_err(|e| (e, false))?;
        parse_batch_content(&content, req).map_err(|e| (e, false))
    }

    async fn translate_google(
        &self,
        req: &BatchRequest<'_>,
    ) -> std::result::Result<Vec<String>, (Ao3Error, bool)> {
        let prompt = prompt::build(
            self.family,
            req.source_hint,
            req.target,
            req.blocks,
            req.nonce,
            req.prev_context,
            req.work_meta,
            req.glossary,
            req.strict,
        );
        let (temperature, top_p) = self.family.sampling_params();
        let body = json!({
            "systemInstruction": {"parts": [{"text": prompt.system}]},
            "contents": [{"role": "user", "parts": [{"text": prompt.user}]}],
            "generationConfig": {
                "temperature": temperature,
                "topP": top_p,
                "maxOutputTokens": max_output_tokens(req),
            },
        });
        let url = if self.endpoint.contains(":generateContent") {
            self.endpoint.clone()
        } else {
            let model = percent_encode(&self.model, SpaceMode::Percent20);
            format!("{}/models/{model}:generateContent", self.endpoint)
        };
        let mut builder = self
            .http
            .post(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&body);
        if let Some(key) = &self.api_key {
            builder = builder.header("x-goog-api-key", key.expose());
        }
        let response = builder.send().await.map_err(|e| {
            (
                Ao3Error::TranslationUnavailable(format!("provider request failed: {e}")),
                true,
            )
        })?;
        let status = response.status().as_u16();
        let text = read_capped(response).await.map_err(|e| (e, false))?;
        if !(200..300).contains(&status) {
            let retryable = status == 429 || status >= 500;
            return Err((
                Ao3Error::TranslationFailed(provider_error_message(
                    &text,
                    status,
                    self.api_key.as_ref(),
                )),
                retryable,
            ));
        }
        let value: Value = serde_json::from_str(&text).map_err(|_| {
            (
                Ao3Error::TranslationFailed("provider returned invalid JSON".into()),
                false,
            )
        })?;
        let content =
            extract_google_content(&value, self.api_key.as_ref()).map_err(|e| (e, false))?;
        parse_batch_content(&content, req).map_err(|e| (e, false))
    }

    async fn translate_libre(
        &self,
        req: &BatchRequest<'_>,
    ) -> std::result::Result<Vec<String>, (Ao3Error, bool)> {
        let Some(target_code) = req.target.libre_code() else {
            return Err((
                Ao3Error::Config(format!(
                    "LibreTranslate does not support {}",
                    req.target.bcp47
                )),
                false,
            ));
        };
        let source_code = req
            .source_hint
            .and_then(super::languages::from_declared)
            .and_then(|l| l.libre_code())
            .unwrap_or("auto");

        let mut results = Vec::with_capacity(req.blocks.len());
        for block in req.blocks {
            let fmt = if block.contains('<') { "html" } else { "text" };
            let translated = match self
                .post_libre_block(block, source_code, target_code, fmt)
                .await
            {
                Ok(text) => text,
                // Some LibreTranslate/NLLB servers expose Portuguese as `pt` rather than `pb`.
                Err((_, false)) if target_code == "pb" => {
                    self.post_libre_block(block, source_code, "pt", fmt).await?
                }
                Err(err) => return Err(err),
            };
            results.push(translated);
        }
        Ok(results)
    }

    async fn post_libre_block(
        &self,
        block: &str,
        source_code: &str,
        target_code: &str,
        format: &str,
    ) -> std::result::Result<String, (Ao3Error, bool)> {
        let mut payload = json!({
            "q": block,
            "source": source_code,
            "target": target_code,
            "format": format,
        });
        if let Some(key) = &self.api_key
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("api_key".into(), Value::String(key.expose().to_string()));
        }
        let response = self
            .http
            .post(endpoint_path(&self.endpoint, "translate"))
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&payload)
            .send()
            .await
            .map_err(|e| {
                (
                    Ao3Error::TranslationUnavailable(format!("LibreTranslate failed: {e}")),
                    true,
                )
            })?;
        let status = response.status().as_u16();
        let text = read_capped(response).await.map_err(|e| (e, false))?;
        if !(200..300).contains(&status) {
            let retryable = status == 429 || status >= 500;
            return Err((
                Ao3Error::TranslationFailed(provider_error_message(
                    &text,
                    status,
                    self.api_key.as_ref(),
                )),
                retryable,
            ));
        }
        let value: Value = serde_json::from_str(&text).map_err(|_| {
            (
                Ao3Error::TranslationFailed("LibreTranslate returned invalid JSON".into()),
                false,
            )
        })?;
        value
            .get("translatedText")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                (
                    Ao3Error::TranslationMalformed("LibreTranslate missing translatedText".into()),
                    false,
                )
            })
    }
}

fn parse_batch_content(content: &str, req: &BatchRequest<'_>) -> Result<Vec<String>> {
    prompt::parse_response_detailed(content, req.blocks.len(), req.nonce)
        .map_err(|e| Ao3Error::TranslationMalformed(e.to_string()))
}

fn extract_openai_content(value: &Value, key: Option<&SecretString>) -> Result<String> {
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("provider error");
        return Err(Ao3Error::TranslationFailed(provider_error_message(
            message, 200, key,
        )));
    }
    let choice = value
        .get("choices")
        .and_then(|c| c.get(0))
        .ok_or_else(|| Ao3Error::TranslationMalformed("provider returned no choices".into()))?;
    if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
        if matches!(reason, "content_filter" | "safety") {
            return Err(Ao3Error::TranslationRefused(format!(
                "provider safety filter stopped translation (finish_reason {reason})"
            )));
        }
        if reason == "length" {
            return Err(Ao3Error::TranslationMalformed(
                "provider response was truncated at token limit".into(),
            ));
        }
    }
    let message = choice.get("message");
    if let Some(refusal) = message
        .and_then(|m| m.get("refusal"))
        .and_then(Value::as_str)
        && !refusal.trim().is_empty()
    {
        return Err(Ao3Error::TranslationRefused(refusal.to_string()));
    }
    let content = message
        .and_then(|m| m.get("content"))
        .or_else(|| choice.get("text"));
    match content {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text.clone()),
        Some(Value::Array(parts)) => {
            let mut out = String::new();
            for part in parts {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    out.push_str(text);
                }
            }
            if out.trim().is_empty() {
                Err(Ao3Error::TranslationMalformed(
                    "provider returned empty message".into(),
                ))
            } else {
                Ok(out)
            }
        }
        _ => Err(Ao3Error::TranslationMalformed(
            "provider returned no message content".into(),
        )),
    }
}

fn extract_google_content(value: &Value, key: Option<&SecretString>) -> Result<String> {
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("provider error");
        return Err(Ao3Error::TranslationFailed(provider_error_message(
            message, 200, key,
        )));
    }
    if let Some(reason) = value
        .get("promptFeedback")
        .and_then(|f| f.get("blockReason"))
        .and_then(Value::as_str)
    {
        return Err(Ao3Error::TranslationRefused(format!(
            "provider blocked prompt ({reason})"
        )));
    }
    let candidate = value
        .get("candidates")
        .and_then(|c| c.get(0))
        .ok_or_else(|| Ao3Error::TranslationMalformed("provider returned no candidates".into()))?;
    if let Some(reason) = candidate.get("finishReason").and_then(Value::as_str) {
        if matches!(
            reason,
            "SAFETY" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "SPII" | "RECITATION"
        ) {
            return Err(Ao3Error::TranslationRefused(format!(
                "provider stopped translation (finishReason {reason})"
            )));
        }
        if reason == "MAX_TOKENS" {
            return Err(Ao3Error::TranslationMalformed(
                "provider response was truncated at token limit".into(),
            ));
        }
    }
    let parts = candidate
        .get("content")
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
        .ok_or_else(|| {
            Ao3Error::TranslationMalformed("provider returned empty candidate".into())
        })?;
    let mut out = String::new();
    for part in parts {
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            out.push_str(text);
        }
    }
    if out.trim().is_empty() {
        return Err(Ao3Error::TranslationMalformed(
            "provider returned empty message".into(),
        ));
    }
    Ok(out)
}

fn max_output_tokens(req: &BatchRequest<'_>) -> usize {
    let eff: usize = req
        .blocks
        .iter()
        .map(|b| html::effective_len(&html::text_of(b)))
        .sum();
    (eff * 2).clamp(512, 8_192)
}

fn endpoint_path(base: &str, suffix: &str) -> String {
    let base = base.trim_end_matches('/');
    let suffix = suffix.trim_start_matches('/');
    if base.ends_with(suffix) {
        base.to_string()
    } else {
        format!("{base}/{suffix}")
    }
}

async fn read_capped(mut response: reqwest::Response) -> Result<String> {
    if let Some(len) = response.content_length()
        && len > consts::TRANSLATION_MAX_RESPONSE_BYTES as u64
    {
        return Err(Ao3Error::TranslationFailed(
            "provider response exceeded byte cap".into(),
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| Ao3Error::TranslationUnavailable(format!("read provider body: {e}")))?
    {
        if bytes.len() + chunk.len() > consts::TRANSLATION_MAX_RESPONSE_BYTES {
            return Err(Ao3Error::TranslationFailed(
                "provider response exceeded byte cap".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn provider_error_message(body: &str, status: u16, key: Option<&SecretString>) -> String {
    let raw = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| {
                    e.get("message")
                        .and_then(Value::as_str)
                        .or_else(|| e.as_str())
                })
                .map(str::to_string)
        })
        .unwrap_or_else(|| format!("HTTP {status}"));
    let mut cleaned = raw.chars().take(240).collect::<String>();
    if let Some(secret) = key
        && !secret.is_empty()
    {
        cleaned = cleaned.replace(secret.expose(), "[redacted]");
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_and_google_refusals_map_to_translation_refused() {
        let oa = json!({"choices":[{"finish_reason":"content_filter","message":{"content":""}}]});
        assert!(matches!(
            extract_openai_content(&oa, None),
            Err(Ao3Error::TranslationRefused(_))
        ));

        let oa_refusal = json!({"choices":[{"message":{"refusal":"Cannot translate this."}}]});
        assert!(matches!(
            extract_openai_content(&oa_refusal, None),
            Err(Ao3Error::TranslationRefused(_))
        ));

        let g = json!({"candidates":[{"finishReason":"SAFETY","content":{"parts":[]}}]});
        assert!(matches!(
            extract_google_content(&g, None),
            Err(Ao3Error::TranslationRefused(_))
        ));
    }
}
