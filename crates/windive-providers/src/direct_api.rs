use std::collections::HashSet;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use reqwest::{redirect::Policy, Client};
use serde_json::{json, Value};
use windive_core::{format_ui_tree_for_prompt, MemoryEntry, ProviderKind, TurnRequest};

pub use windive_core::model_supports_vision;

const DEFAULT_TIMEOUT_SECS: u64 = 60;

/// Build a hardened `reqwest::Client` with redirects disabled and a 60s timeout.
pub fn build_hardened_client() -> Result<Client> {
    Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(DEFAULT_TIMEOUT_SECS))
        .user_agent("WinDive/0.1 (Windows)")
        .build()
        .context("failed to build hardened HTTP client")
}

pub(crate) fn encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// SecretStore key name for a direct API provider.
pub fn api_key_secret_name(kind: ProviderKind) -> String {
    format!("api_key_{}", kind.as_id())
}

fn validate_api_key(api_key: &str) -> Result<&str> {
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        bail!("API key must not be empty");
    }
    if !trimmed.bytes().all(|b| (33..=126).contains(&b)) {
        bail!("API key contains invalid characters or whitespace");
    }
    Ok(trimmed)
}

const MAX_CONTEXT_HISTORY_TURNS: usize = 6;

fn clean_base64_png(raw: Option<&str>) -> Option<&str> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = if trimmed.starts_with("data:") {
        trimmed
            .split_once(";base64,")
            .map(|(_, data)| data.trim())
            .unwrap_or(trimmed)
    } else {
        trimmed
    };
    if stripped.is_empty() {
        None
    } else {
        Some(stripped)
    }
}

fn truncate_text(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let s: String = trimmed.chars().take(max_chars).collect();
        format!("{s}…")
    }
}

fn recent_conversation_turns(history: &[MemoryEntry]) -> Vec<(String, String)> {
    let start = history.len().saturating_sub(MAX_CONTEXT_HISTORY_TURNS);
    history[start..]
        .iter()
        .filter_map(|entry| {
            let p = entry.prompt.trim();
            let r = entry.response.trim();
            if p.is_empty() || r.is_empty() {
                None
            } else {
                Some((truncate_text(p, 500), truncate_text(r, 800)))
            }
        })
        .collect()
}

fn recommended_vision_model_hint(kind: ProviderKind) -> String {
    let default_model = kind.default_model();
    if model_supports_vision(kind, default_model) {
        format!("\"{default_model}\"")
    } else {
        "a vision-capable model (e.g., Gemini 3.8 Flash, Claude Sonnet, GPT-6.2, or Llama 4 Scout)"
            .to_string()
    }
}

/// Build the user message text for a turn, including window/browser context, image-mapped
/// UI Automation elements, previous outcomes, and a clear fallback notice when a screenshot
/// is omitted because the selected model is text-only.
pub fn build_grounded_user_prompt(
    req: &TurnRequest,
    model: &str,
    vision_stripped: bool,
) -> String {
    let mut sections = vec![req.prompt.clone()];

    let mut meta_lines = Vec::new();
    if let Some(title) = req.active_window_title.as_deref().filter(|s| !s.trim().is_empty()) {
        meta_lines.push(format!("Active window: {}", title.trim()));
    }
    if let Some(proc_name) = req.active_process.as_deref().filter(|s| !s.trim().is_empty()) {
        meta_lines.push(format!("Active process: {}", proc_name.trim()));
    }
    if let Some(browser) = req.browser_context.as_ref().filter(|b| b.is_browser) {
        let mut parts = Vec::new();
        if let Some(name) = browser.browser_name.as_deref().filter(|s| !s.trim().is_empty()) {
            parts.push(format!("browser={}", name.trim()));
        }
        if let Some(title) = browser.page_title.as_deref().filter(|s| !s.trim().is_empty()) {
            parts.push(format!("title=\"{}\"", title.trim()));
        }
        if let Some(url) = browser.url.as_deref().filter(|s| !s.trim().is_empty()) {
            parts.push(format!("url={}", url.trim()));
        }
        parts.push(format!("interactiveElements={}", browser.interactive_count));
        meta_lines.push(format!("Browser context: {}", parts.join(" | ")));
    }
    if !req.open_windows.is_empty() {
        meta_lines.push(format!("Open windows: {}", req.open_windows.join(" | ")));
    }
    if !meta_lines.is_empty() {
        sections.push(format!("Screen & window context:\n{}", meta_lines.join("\n")));
    }

    if let Some(tree) = format_ui_tree_for_prompt(req) {
        let header = if req.image_width.is_some() && req.image_height.is_some() {
            "Active window UI Automation elements (coordinates mapped to screenshot image space):"
        } else {
            "Active window UI Automation elements (with @(cx, cy) screen coordinates):"
        };
        sections.push(format!("{header}\n{tree}"));
    }

    if !req.previous_outcomes.is_empty() {
        let outcomes: Vec<String> = req
            .previous_outcomes
            .iter()
            .map(|o| {
                let status = if o.succeeded { "OK" } else { "FAILED" };
                if o.detail.trim().is_empty() {
                    format!("- [{status}] {}", o.action_label)
                } else {
                    format!("- [{status}] {}: {}", o.action_label, o.detail.trim())
                }
            })
            .collect();
        sections.push(format!("Previous action outcomes:\n{}", outcomes.join("\n")));
    }

    if vision_stripped {
        let hint = recommended_vision_model_hint(req.provider);
        sections.push(format!(
            "[Vision note: A desktop screenshot was captured, but model \"{}\" is text-only and cannot view image pixels. Ground your reply strictly in the Screen & window context, Browser context, UI Automation elements, and Previous action outcomes above—never invent unseen visual details. If pixel-level inspection is required, recommend switching to {hint}.]",
            model.trim()
        ));
    }

    sections.join("\n\n")
}

/// Build an OpenAI-compatible chat completions payload (`Groq`, `OpenRouter`, `OpenAI`, `OpenCode Go`).
/// Returns `(payload, sent_multimodal)`.
pub fn build_openai_compat_payload(
    req: &TurnRequest,
    model: &str,
    system_prompt: &str,
    clean_b64: Option<&str>,
    allow_vision: bool,
) -> (Value, bool) {
    let sent_multimodal = clean_b64.is_some() && allow_vision;
    let vision_stripped = clean_b64.is_some() && !allow_vision;
    let user_prompt = build_grounded_user_prompt(req, model, vision_stripped);

    let user_content = match clean_b64 {
        Some(b64) if allow_vision => json!([
            { "type": "text", "text": user_prompt },
            {
                "type": "image_url",
                "image_url": {
                    "url": format!("data:image/png;base64,{b64}")
                }
            }
        ]),
        _ => json!(user_prompt),
    };

    let mut messages = vec![json!({ "role": "system", "content": system_prompt })];
    for (prev_user, prev_assistant) in recent_conversation_turns(&req.conversation_history) {
        messages.push(json!({ "role": "user", "content": prev_user }));
        messages.push(json!({ "role": "assistant", "content": prev_assistant }));
    }
    messages.push(json!({ "role": "user", "content": user_content }));

    (
        json!({
            "model": model,
            "messages": messages,
            "stream": false
        }),
        sent_multimodal,
    )
}

/// Build an Anthropic Messages API payload (`system`, multi-turn `messages`, optional PNG image block).
pub fn build_anthropic_payload(
    req: &TurnRequest,
    model: &str,
    system_prompt: &str,
    clean_b64: Option<&str>,
    allow_vision: bool,
) -> Value {
    let vision_stripped = clean_b64.is_some() && !allow_vision;
    let user_prompt = build_grounded_user_prompt(req, model, vision_stripped);

    let mut content_blocks = Vec::new();
    if let Some(b64) = clean_b64.filter(|_| allow_vision) {
        content_blocks.push(json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": "image/png",
                "data": b64
            }
        }));
    }
    content_blocks.push(json!({
        "type": "text",
        "text": user_prompt
    }));

    let mut messages = Vec::new();
    for (prev_user, prev_assistant) in recent_conversation_turns(&req.conversation_history) {
        messages.push(json!({
            "role": "user",
            "content": [{ "type": "text", "text": prev_user }]
        }));
        messages.push(json!({
            "role": "assistant",
            "content": [{ "type": "text", "text": prev_assistant }]
        }));
    }
    messages.push(json!({ "role": "user", "content": content_blocks }));

    json!({
        "model": model,
        "max_tokens": 2048,
        "system": system_prompt,
        "messages": messages
    })
}

/// Build a Gemini `generateContent` payload (`systemInstruction`, multi-turn `contents`, optional `inline_data`).
pub fn build_gemini_payload(
    req: &TurnRequest,
    model: &str,
    system_prompt: &str,
    clean_b64: Option<&str>,
    allow_vision: bool,
) -> Value {
    let vision_stripped = clean_b64.is_some() && !allow_vision;
    let user_prompt = build_grounded_user_prompt(req, model, vision_stripped);

    let mut parts = Vec::new();
    if let Some(b64) = clean_b64.filter(|_| allow_vision) {
        parts.push(json!({
            "inline_data": {
                "mime_type": "image/png",
                "data": b64
            }
        }));
    }
    parts.push(json!({ "text": user_prompt }));

    let mut contents = Vec::new();
    for (prev_user, prev_assistant) in recent_conversation_turns(&req.conversation_history) {
        contents.push(json!({
            "role": "user",
            "parts": [{ "text": prev_user }]
        }));
        contents.push(json!({
            "role": "model",
            "parts": [{ "text": prev_assistant }]
        }));
    }
    contents.push(json!({
        "role": "user",
        "parts": parts
    }));

    json!({
        "systemInstruction": {
            "parts": [{ "text": system_prompt }]
        },
        "contents": contents
    })
}

fn is_chat_candidate_model(id: &str) -> bool {
    let m = id.to_ascii_lowercase();
    let excluded = [
        "embedding",
        "embed-",
        "whisper",
        "tts",
        "moderation",
        "dall-e",
        "sora",
        "transcribe",
        "aqa",
        "imagen",
        "veo",
    ];
    !excluded.iter().any(|kw| m.contains(kw))
}

fn merge_recommended_and_live_models(kind: ProviderKind, live: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut merged = Vec::new();

    if kind == ProviderKind::OpenRouter {
        for rec in kind.recommended_models() {
            if rec.ends_with(":free") && seen.insert((*rec).to_string()) {
                merged.push((*rec).to_string());
            }
        }
        for id in &live {
            let trimmed = id.trim();
            if trimmed.ends_with(":free") && seen.insert(trimmed.to_string()) {
                merged.push(trimmed.to_string());
            }
        }
    }

    for rec in kind.recommended_models() {
        let s = (*rec).to_string();
        if seen.insert(s.clone()) {
            merged.push(s);
        }
    }

    for id in live {
        let trimmed = id.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            merged.push(trimmed.to_string());
        }
    }

    merged
}

pub struct DirectApiClient {
    client: Client,
}

impl DirectApiClient {
    pub fn new() -> Result<Self> {
        Ok(Self {
            client: build_hardened_client()?,
        })
    }

    /// Verify an API key against the provider's real health-check / models endpoint.
    pub async fn verify_key(&self, kind: ProviderKind, api_key: &str) -> Result<String> {
        let key = validate_api_key(api_key)?;
        if !kind.is_direct_api() {
            bail!(
                "{} is a CLI/ACP provider and does not use a direct API key",
                kind.display_name()
            );
        }

        match kind {
            ProviderKind::Groq => {
                let resp = self
                    .client
                    .get("https://api.groq.com/openai/v1/models")
                    .bearer_auth(key)
                    .send()
                    .await
                    .context("Groq verification request failed")?;
                handle_verify_response("Groq", resp).await
            }
            ProviderKind::OpenRouter => {
                let resp = self
                    .client
                    .get("https://openrouter.ai/api/v1/models")
                    .bearer_auth(key)
                    .send()
                    .await
                    .context("OpenRouter verification request failed")?;
                handle_verify_response("OpenRouter", resp).await
            }
            ProviderKind::OpenAi => {
                let resp = self
                    .client
                    .get("https://api.openai.com/v1/models")
                    .bearer_auth(key)
                    .send()
                    .await
                    .context("OpenAI verification request failed")?;
                handle_verify_response("OpenAI", resp).await
            }
            ProviderKind::Anthropic => {
                let resp = self
                    .client
                    .get("https://api.anthropic.com/v1/models")
                    .header("x-api-key", key)
                    .header("anthropic-version", "2023-06-01")
                    .send()
                    .await
                    .context("Anthropic verification request failed")?;
                handle_verify_response("Anthropic", resp).await
            }
            ProviderKind::Gemini => {
                let resp = self
                    .client
                    .get("https://generativelanguage.googleapis.com/v1beta/models")
                    .header("x-goog-api-key", key)
                    .send()
                    .await
                    .context("Gemini verification request failed")?;
                handle_verify_response("Gemini", resp).await
            }
            ProviderKind::OpenCodeGo => {
                let primary = self
                    .client
                    .get("https://opencode.ai/inference/go/v1/models")
                    .bearer_auth(key)
                    .send()
                    .await;
                match primary {
                    Ok(resp) if resp.status().as_u16() != 404 => {
                        handle_verify_response("OpenCode Go", resp).await
                    }
                    _ => {
                        let fallback = self
                            .client
                            .get("https://api.opencode.ai/v1/models")
                            .bearer_auth(key)
                            .send()
                            .await
                            .context("OpenCode Go verification request failed")?;
                        handle_verify_response("OpenCode Go", fallback).await
                    }
                }
            }
            _ => bail!("Unsupported direct API provider: {}", kind.display_name()),
        }
    }

    /// Query the provider's live `/models` endpoint, filter non-chat models,
    /// prioritize `kind.recommended_models()` at the top, and deduplicate.
    pub async fn list_models(&self, kind: ProviderKind, api_key: &str) -> Result<Vec<String>> {
        let key = validate_api_key(api_key)?;
        if !kind.is_direct_api() {
            bail!(
                "{} is a CLI/ACP provider and does not use a direct API key",
                kind.display_name()
            );
        }

        let body = match kind {
            ProviderKind::Groq => {
                let resp = self
                    .client
                    .get("https://api.groq.com/openai/v1/models")
                    .bearer_auth(key)
                    .send()
                    .await
                    .context("Groq models request failed")?;
                read_json_or_error("Groq", resp).await?
            }
            ProviderKind::OpenRouter => {
                let resp = self
                    .client
                    .get("https://openrouter.ai/api/v1/models")
                    .bearer_auth(key)
                    .send()
                    .await
                    .context("OpenRouter models request failed")?;
                read_json_or_error("OpenRouter", resp).await?
            }
            ProviderKind::OpenAi => {
                let resp = self
                    .client
                    .get("https://api.openai.com/v1/models")
                    .bearer_auth(key)
                    .send()
                    .await
                    .context("OpenAI models request failed")?;
                read_json_or_error("OpenAI", resp).await?
            }
            ProviderKind::Anthropic => {
                let resp = self
                    .client
                    .get("https://api.anthropic.com/v1/models")
                    .header("x-api-key", key)
                    .header("anthropic-version", "2023-06-01")
                    .send()
                    .await
                    .context("Anthropic models request failed")?;
                read_json_or_error("Anthropic", resp).await?
            }
            ProviderKind::Gemini => {
                let resp = self
                    .client
                    .get("https://generativelanguage.googleapis.com/v1beta/models")
                    .header("x-goog-api-key", key)
                    .send()
                    .await
                    .context("Gemini models request failed")?;
                read_json_or_error("Gemini", resp).await?
            }
            ProviderKind::OpenCodeGo => {
                let primary = self
                    .client
                    .get("https://opencode.ai/inference/go/v1/models")
                    .bearer_auth(key)
                    .send()
                    .await;
                match primary {
                    Ok(resp) if resp.status().as_u16() != 404 => {
                        read_json_or_error("OpenCode Go", resp).await?
                    }
                    _ => {
                        let fallback = self
                            .client
                            .get("https://api.opencode.ai/v1/models")
                            .bearer_auth(key)
                            .send()
                            .await
                            .context("OpenCode Go models request failed")?;
                        read_json_or_error("OpenCode Go", fallback).await?
                    }
                }
            }
            _ => unreachable!(),
        };

        let live_models = extract_model_ids(kind, &body);
        Ok(merge_recommended_and_live_models(kind, live_models))
    }

    /// Send a chat completion request (with optional base64 PNG screenshot) and return the raw text.
    pub async fn send_chat(
        &self,
        kind: ProviderKind,
        api_key: &str,
        model: &str,
        system_prompt: &str,
        user_prompt: &str,
        screenshot_base64: Option<&str>,
        ui_tree: Option<&str>,
    ) -> Result<String> {
        let req = TurnRequest {
            prompt: user_prompt.to_string(),
            provider: kind,
            model: Some(model.to_string()),
            share_screen: screenshot_base64.is_some(),
            screenshot_base64: screenshot_base64.map(str::to_string),
            ui_tree: ui_tree.map(str::to_string),
            ..Default::default()
        };
        self.send_turn(&req, api_key, model, system_prompt).await
    }

    /// Send a full [`TurnRequest`] (with screenshot, browser context, image-mapped UIA elements,
    /// conversation history, and previous outcomes) to the direct API provider.
    pub async fn send_turn(
        &self,
        req: &TurnRequest,
        api_key: &str,
        model: &str,
        system_prompt: &str,
    ) -> Result<String> {
        let kind = req.provider;
        let key = validate_api_key(api_key)?;
        if !kind.is_direct_api() {
            bail!(
                "{} is not a direct API provider",
                kind.display_name()
            );
        }

        let clean_b64 = clean_base64_png(req.screenshot_base64.as_deref());
        let allow_vision = clean_b64.is_some() && model_supports_vision(kind, model);

        match kind {
            ProviderKind::Groq
            | ProviderKind::OpenRouter
            | ProviderKind::OpenAi
            | ProviderKind::OpenCodeGo => {
                let endpoint = match kind {
                    ProviderKind::Groq => "https://api.groq.com/openai/v1/chat/completions",
                    ProviderKind::OpenRouter => "https://openrouter.ai/api/v1/chat/completions",
                    ProviderKind::OpenAi => "https://api.openai.com/v1/chat/completions",
                    ProviderKind::OpenCodeGo => "https://opencode.ai/inference/go/v1/chat/completions",
                    _ => unreachable!(),
                };

                let (payload, sent_multimodal) = build_openai_compat_payload(
                    req,
                    model,
                    system_prompt,
                    clean_b64,
                    allow_vision,
                );

                let resp = self
                    .send_openai_compat_request(kind, key, endpoint, &payload)
                    .await?;
                let status = resp.status();
                let text = resp
                    .text()
                    .await
                    .with_context(|| format!("failed reading {} response body", kind.display_name()))?;

                if !status.is_success() {
                    let lower = text.to_ascii_lowercase();
                    let should_retry_plain = sent_multimodal
                        && status.as_u16() == 400
                        && (lower.contains("content must be a string")
                            || lower.contains("vision")
                            || lower.contains("image"));
                    if should_retry_plain {
                        let (plain_payload, _) = build_openai_compat_payload(
                            req,
                            model,
                            system_prompt,
                            clean_b64,
                            false,
                        );
                        let retry_resp = self
                            .send_openai_compat_request(kind, key, endpoint, &plain_payload)
                            .await?;
                        let body = read_json_or_error(kind.display_name(), retry_resp).await?;
                        return extract_openai_text(&body);
                    }
                    let snippet: String = text.chars().take(320).collect();
                    bail!(
                        "{} returned HTTP {}: {}",
                        kind.display_name(),
                        status.as_u16(),
                        snippet
                    );
                }

                let body: Value = serde_json::from_str(&text)
                    .with_context(|| format!("{} returned invalid JSON", kind.display_name()))?;
                extract_openai_text(&body)
            }
            ProviderKind::Anthropic => {
                let payload =
                    build_anthropic_payload(req, model, system_prompt, clean_b64, allow_vision);

                let resp = self
                    .client
                    .post("https://api.anthropic.com/v1/messages")
                    .header("x-api-key", key)
                    .header("anthropic-version", "2023-06-01")
                    .json(&payload)
                    .send()
                    .await
                    .context("Anthropic chat request failed")?;
                let body = read_json_or_error("Anthropic", resp).await?;
                extract_anthropic_text(&body)
            }
            ProviderKind::Gemini => {
                let payload =
                    build_gemini_payload(req, model, system_prompt, clean_b64, allow_vision);

                let resp = self.send_gemini_chat_request(key, model, &payload).await?;
                let status = resp.status();
                let resp = if status.as_u16() == 503 || status.as_u16() == 429 {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    let retry_resp = self.send_gemini_chat_request(key, model, &payload).await?;
                    if retry_resp.status().as_u16() == 503 && model != "gemini-flash-latest" {
                        self.send_gemini_chat_request(key, "gemini-flash-latest", &payload)
                            .await?
                    } else {
                        retry_resp
                    }
                } else {
                    resp
                };
                let body = read_json_or_error("Gemini", resp).await?;
                extract_gemini_text(&body)
            }
            _ => unreachable!(),
        }
    }

    async fn send_openai_compat_request(
        &self,
        kind: ProviderKind,
        key: &str,
        endpoint: &str,
        payload: &Value,
    ) -> Result<reqwest::Response> {
        let mut req = self.client.post(endpoint).bearer_auth(key).json(payload);
        if kind == ProviderKind::OpenRouter {
            req = req
                .header("HTTP-Referer", "https://windive.app")
                .header("X-Title", "WinDive");
        }

        let resp = req.send().await;
        if kind == ProviderKind::OpenCodeGo {
            match resp {
                Ok(r) if r.status().as_u16() != 404 => Ok(r),
                _ => self
                    .client
                    .post("https://api.opencode.ai/v1/chat/completions")
                    .bearer_auth(key)
                    .json(payload)
                    .send()
                    .await
                    .context("OpenCode Go chat request failed"),
            }
        } else {
            resp.with_context(|| format!("{} chat request failed", kind.display_name()))
        }
    }

    async fn send_gemini_chat_request(
        &self,
        key: &str,
        model: &str,
        payload: &Value,
    ) -> Result<reqwest::Response> {
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
            encode_path_segment(model)
        );
        self.client
            .post(&url)
            .header("x-goog-api-key", key)
            .json(payload)
            .send()
            .await
            .context("Gemini chat request failed")
    }
}

async fn handle_verify_response(provider_name: &str, resp: reqwest::Response) -> Result<String> {
    let status = resp.status();
    if status.is_success() {
        return Ok(format!("{} API key verified (HTTP {})", provider_name, status.as_u16()));
    }
    let err_text = resp.text().await.unwrap_or_default();
    let snippet: String = err_text.chars().take(240).collect();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        bail!("{} rejected the API key (HTTP {}): {}", provider_name, status.as_u16(), snippet);
    }
    bail!(
        "{} verification failed (HTTP {}): {}",
        provider_name,
        status.as_u16(),
        snippet
    );
}

async fn read_json_or_error(provider_name: &str, resp: reqwest::Response) -> Result<Value> {
    let status = resp.status();
    let text = resp
        .text()
        .await
        .with_context(|| format!("failed reading {} response body", provider_name))?;
    if !status.is_success() {
        let snippet: String = text.chars().take(320).collect();
        bail!(
            "{} returned HTTP {}: {}",
            provider_name,
            status.as_u16(),
            snippet
        );
    }
    serde_json::from_str(&text)
        .with_context(|| format!("{} returned invalid JSON", provider_name))
}

pub fn extract_openai_text(body: &Value) -> Result<String> {
    let content = body
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .ok_or_else(|| anyhow!("OpenAI-compatible response missing choices[0].message.content"))?;

    if let Some(s) = content.as_str() {
        return Ok(s.to_string());
    }
    if let Some(arr) = content.as_array() {
        let joined: Vec<&str> = arr
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect();
        if !joined.is_empty() {
            return Ok(joined.join("\n"));
        }
    }
    bail!("OpenAI-compatible response had unsupported content format")
}

pub fn extract_anthropic_text(body: &Value) -> Result<String> {
    let blocks = body
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("Anthropic response missing content array"))?;

    let text: Vec<&str> = blocks
        .iter()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect();

    if text.is_empty() {
        bail!("Anthropic response contained no text blocks");
    }
    Ok(text.join("\n"))
}

pub fn extract_gemini_text(body: &Value) -> Result<String> {
    let parts = body
        .get("candidates")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("Gemini response missing candidates[0].content.parts"))?;

    let text: Vec<&str> = parts
        .iter()
        .filter_map(|p| p.get("text").and_then(Value::as_str))
        .collect();

    if text.is_empty() {
        bail!("Gemini response contained no text parts");
    }
    Ok(text.join("\n"))
}

pub fn extract_model_ids(kind: ProviderKind, body: &Value) -> Vec<String> {
    match kind {
        ProviderKind::Gemini => body
            .get("models")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter(|entry| {
                        entry
                            .get("supportedGenerationMethods")
                            .and_then(Value::as_array)
                            .map(|methods| {
                                methods
                                    .iter()
                                    .any(|m| m.as_str() == Some("generateContent"))
                            })
                            .unwrap_or(true)
                    })
                    .filter_map(|entry| entry.get("name").and_then(Value::as_str))
                    .map(|name| name.strip_prefix("models/").unwrap_or(name).to_string())
                    .filter(|id| is_chat_candidate_model(id))
                    .collect()
            })
            .unwrap_or_default(),
        _ => body
            .get("data")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|entry| entry.get("id").and_then(Value::as_str))
                    .map(str::to_string)
                    .filter(|id| is_chat_candidate_model(id))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_openai_text_response() {
        let val = json!({
            "choices": [{ "message": { "content": "{\"message\":\"ok\",\"actions\":[]}" } }]
        });
        let text = extract_openai_text(&val).unwrap();
        assert!(text.contains("ok"));
    }

    #[test]
    fn parses_anthropic_text_response() {
        let val = json!({
            "content": [{ "type": "text", "text": "hello from claude" }]
        });
        assert_eq!(extract_anthropic_text(&val).unwrap(), "hello from claude");
    }

    #[test]
    fn parses_gemini_text_response() {
        let val = json!({
            "candidates": [{ "content": { "parts": [{ "text": "hello from gemini" }] } }]
        });
        assert_eq!(extract_gemini_text(&val).unwrap(), "hello from gemini");
    }

    #[test]
    fn rejects_empty_or_whitespace_key() {
        assert!(validate_api_key("").is_err());
        assert!(validate_api_key("   ").is_err());
        assert!(validate_api_key("bad key").is_err());
        assert_eq!(validate_api_key("  gsk_test_123  ").unwrap(), "gsk_test_123");
    }

    #[test]
    fn vision_support_includes_2026_models() {
        assert!(model_supports_vision(ProviderKind::OpenAi, "gpt-6.2-sol"));
        assert!(model_supports_vision(ProviderKind::Gemini, "gemini-4-neon"));
        assert!(model_supports_vision(ProviderKind::Gemini, "gemini-3.8-flash"));
        assert!(model_supports_vision(ProviderKind::Anthropic, "claude-sonnet-5-5"));
        assert!(model_supports_vision(ProviderKind::OpenCodeGo, "opencode-go/kimi-k3"));
        assert!(model_supports_vision(
            ProviderKind::Groq,
            "meta-llama/llama-4-scout-17b-16e-instruct"
        ));
        assert!(!model_supports_vision(
            ProviderKind::Groq,
            "openai/gpt-oss-120b"
        ));
    }

    #[test]
    fn extracts_and_filters_gemini_and_openai_models() {
        let gemini_json = json!({
            "models": [
                {
                    "name": "models/gemini-4-neon",
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/text-embedding-004",
                    "supportedGenerationMethods": ["embedContent"]
                }
            ]
        });
        let gemini_ids = extract_model_ids(ProviderKind::Gemini, &gemini_json);
        assert_eq!(gemini_ids, vec!["gemini-4-neon".to_string()]);

        let groq_json = json!({
            "data": [
                { "id": "openai/gpt-oss-120b" },
                { "id": "whisper-large-v3-turbo" },
                { "id": "llama-3.3-70b-versatile" }
            ]
        });
        let groq_ids = extract_model_ids(ProviderKind::Groq, &groq_json);
        assert_eq!(
            groq_ids,
            vec![
                "openai/gpt-oss-120b".to_string(),
                "llama-3.3-70b-versatile".to_string()
            ]
        );

        let merged = merge_recommended_and_live_models(
            ProviderKind::Groq,
            vec!["openai/gpt-oss-120b".to_string(), "custom-model".to_string()],
        );
        assert_eq!(merged[0], "llama-3.3-70b-versatile");
        assert!(merged.contains(&"custom-model".to_string()));
        assert_eq!(
            merged.iter().filter(|m| m.as_str() == "openai/gpt-oss-120b").count(),
            1
        );

        let or_merged = merge_recommended_and_live_models(
            ProviderKind::OpenRouter,
            vec![
                "openai/gpt-6.2-sol".to_string(),
                "custom/model:free".to_string(),
                "custom/paid-model".to_string(),
            ],
        );
        let first_paid_idx = or_merged.iter().position(|m| !m.ends_with(":free")).unwrap();
        let custom_free_idx = or_merged.iter().position(|m| m == "custom/model:free").unwrap();
        assert!(custom_free_idx < first_paid_idx);
    }

    fn sample_grounded_request() -> TurnRequest {
        use windive_core::{ActionOutcome, BrowserContext, UiElementInfo};

        TurnRequest {
            prompt: "Which button should I click to submit?".to_string(),
            provider: ProviderKind::Groq,
            model: Some("meta-llama/llama-4-scout-17b-16e-instruct".to_string()),
            share_screen: true,
            screenshot_base64: Some("data:image/png;base64,iVBORw0KGgo=".to_string()),
            active_window_title: Some("GitHub Pull Request - Microsoft Edge".to_string()),
            active_process: Some("msedge.exe".to_string()),
            screen_x: Some(-1920),
            screen_y: Some(0),
            screen_width: Some(3840),
            screen_height: Some(1080),
            image_width: Some(1600),
            image_height: Some(450),
            open_windows: vec!["GitHub Pull Request - Microsoft Edge".to_string()],
            ui_tree: Some("- [Button] \"RawFallback\" @(-960, 540)".to_string()),
            browser_context: Some(BrowserContext {
                is_browser: true,
                browser_name: Some("Microsoft Edge".to_string()),
                page_title: Some("Pull Request #42".to_string()),
                url: Some("https://github.com/trycua/cua/pull/42".to_string()),
                interactive_count: 14,
            }),
            ui_elements: vec![
                UiElementInfo {
                    index: 0,
                    control_type: "Button".to_string(),
                    name: "Submit Review".to_string(),
                    automation_id: Some("submit-btn".to_string()),
                    value_redacted: None,
                    is_password: false,
                    enabled: true,
                    in_web_content: true,
                    actions: vec!["invoke".to_string()],
                    cx: -960,
                    cy: 540,
                    x: -1020,
                    y: 520,
                    width: 120,
                    height: 40,
                },
                UiElementInfo {
                    index: 1,
                    control_type: "Edit".to_string(),
                    name: "API Token".to_string(),
                    automation_id: None,
                    value_redacted: Some("super-secret-value".to_string()),
                    is_password: true,
                    enabled: true,
                    in_web_content: true,
                    actions: vec!["set_value".to_string()],
                    cx: -960,
                    cy: 600,
                    x: -1060,
                    y: 584,
                    width: 200,
                    height: 32,
                },
            ],
            conversation_history: vec![
                MemoryEntry {
                    id: "1".to_string(),
                    timestamp: "2026-12-16T17:00:00Z".to_string(),
                    prompt: "What is on my screen?".to_string(),
                    response: "Microsoft Edge showing Pull Request #42.".to_string(),
                    provider: "Groq".to_string(),
                },
                MemoryEntry {
                    id: "2".to_string(),
                    timestamp: "2026-12-16T17:01:00Z".to_string(),
                    prompt: " ".to_string(),
                    response: "ignored empty turn".to_string(),
                    provider: "Groq".to_string(),
                },
            ],
            step_index: 1,
            max_steps: 10,
            previous_outcomes: vec![ActionOutcome {
                action_label: "Scroll -120".to_string(),
                succeeded: true,
                detail: "OK".to_string(),
            }],
        }
    }

    #[test]
    fn openai_compat_payload_handles_vision_and_text_only_grounding() {
        let req = sample_grounded_request();
        let sys = windive_core::build_decision_prompt(&req);
        let clean = clean_base64_png(req.screenshot_base64.as_deref());

        // 1. Vision-capable model: attaches image_url + multi-turn history + image-mapped UIA + browser
        let (vision_payload, sent_mm) = build_openai_compat_payload(
            &req,
            "meta-llama/llama-4-scout-17b-16e-instruct",
            &sys,
            clean,
            true,
        );
        assert!(sent_mm);
        let messages = vision_payload["messages"].as_array().unwrap();
        // system + 1 history pair (user, assistant) + current user = 4
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[1]["role"], "user");
        assert_eq!(messages[1]["content"], "What is on my screen?");
        assert_eq!(messages[2]["role"], "assistant");
        assert_eq!(
            messages[2]["content"],
            "Microsoft Edge showing Pull Request #42."
        );
        let cur_content = messages[3]["content"].as_array().unwrap();
        assert_eq!(cur_content[1]["type"], "image_url");
        assert_eq!(
            cur_content[1]["image_url"]["url"],
            "data:image/png;base64,iVBORw0KGgo="
        );
        let cur_text = cur_content[0]["text"].as_str().unwrap();
        assert!(cur_text.contains("https://github.com/trycua/cua/pull/42"));
        assert!(cur_text.contains("Submit Review"));
        assert!(cur_text.contains("@(400, 225)"));
        assert!(!cur_text.contains("super-secret-value"));
        assert!(cur_text.contains("[password]"));
        assert!(cur_text.contains("Scroll -120"));
        assert!(!cur_text.contains("[Vision note:"));

        // 2. Text-only model: strips image_url, preserves rich UIA/browser/outcomes, adds vision note
        let text_model = "openai/gpt-oss-20b";
        assert!(!model_supports_vision(ProviderKind::Groq, text_model));
        let (text_payload, sent_mm_text) = build_openai_compat_payload(
            &req,
            text_model,
            &sys,
            clean,
            model_supports_vision(ProviderKind::Groq, text_model),
        );
        assert!(!sent_mm_text);
        let plain_msg = text_payload["messages"][3]["content"].as_str().unwrap();
        assert!(plain_msg.contains("https://github.com/trycua/cua/pull/42"));
        assert!(plain_msg.contains("@(400, 225)"));
        assert!(plain_msg.contains("Scroll -120"));
        assert!(plain_msg.contains("[Vision note:"));
        assert!(plain_msg.contains("meta-llama/llama-4-scout-17b-16e-instruct"));
    }

    #[test]
    fn anthropic_and_gemini_payloads_forward_history_browser_uia_and_vision() {
        let mut req = sample_grounded_request();
        req.provider = ProviderKind::Anthropic;
        let sys = windive_core::build_decision_prompt(&req);
        let clean = clean_base64_png(req.screenshot_base64.as_deref());

        let anthropic_payload = build_anthropic_payload(&req, "claude-sonnet-5-5", &sys, clean, true);
        let a_msgs = anthropic_payload["messages"].as_array().unwrap();
        assert_eq!(a_msgs.len(), 3);
        assert_eq!(a_msgs[0]["role"], "user");
        assert_eq!(a_msgs[1]["role"], "assistant");
        assert_eq!(a_msgs[2]["role"], "user");
        let a_blocks = a_msgs[2]["content"].as_array().unwrap();
        assert_eq!(a_blocks[0]["type"], "image");
        assert_eq!(a_blocks[0]["source"]["data"], "iVBORw0KGgo=");
        let a_text = a_blocks[1]["text"].as_str().unwrap();
        assert!(a_text.contains("Pull Request #42"));
        assert!(a_text.contains("@(400, 225)"));
        assert!(!a_text.contains("super-secret-value"));

        req.provider = ProviderKind::Gemini;
        let gemini_payload = build_gemini_payload(&req, "gemini-3.8-flash", &sys, clean, true);
        let g_contents = gemini_payload["contents"].as_array().unwrap();
        assert_eq!(g_contents.len(), 3);
        assert_eq!(g_contents[0]["role"], "user");
        assert_eq!(g_contents[1]["role"], "model");
        assert_eq!(g_contents[2]["role"], "user");
        let g_parts = g_contents[2]["parts"].as_array().unwrap();
        assert_eq!(g_parts[0]["inline_data"]["mime_type"], "image/png");
        assert_eq!(g_parts[0]["inline_data"]["data"], "iVBORw0KGgo=");
        let g_text = g_parts[1]["text"].as_str().unwrap();
        assert!(g_text.contains("https://github.com/trycua/cua/pull/42"));
        assert!(g_text.contains("Scroll -120"));

        // Stripped vision case for Gemini/Anthropic (e.g., empty model name)
        let stripped_gemini = build_gemini_payload(&req, "", &sys, clean, false);
        let sg_parts = stripped_gemini["contents"][2]["parts"].as_array().unwrap();
        assert_eq!(sg_parts.len(), 1);
        assert!(sg_parts[0]["text"].as_str().unwrap().contains("[Vision note:"));
    }
}
