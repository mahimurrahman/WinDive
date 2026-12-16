use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use reqwest::multipart::{Form, Part};
use serde_json::{json, Value};
use uuid::Uuid;

use windive_core::{ProviderKind, SttMode};
use windive_windows::secrets::SecretStore;

use crate::direct_api::{
    api_key_secret_name, build_hardened_client, encode_path_segment, extract_gemini_text,
};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

async fn transcribe_openai_compatible_audio(
    provider_name: &str,
    endpoint: &str,
    api_key: &str,
    model: &str,
    wav_bytes: &[u8],
) -> Result<String> {
    let key = api_key.trim();
    if key.is_empty() {
        bail!("{} API key is required for STT", provider_name);
    }
    if wav_bytes.is_empty() {
        bail!("Audio buffer is empty");
    }

    let client = build_hardened_client()?;
    let file_part = Part::bytes(wav_bytes.to_vec())
        .file_name("audio.wav")
        .mime_str("audio/wav")
        .context("failed to build multipart audio part")?;

    let form = Form::new()
        .text("model", model.to_string())
        .part("file", file_part);

    let resp = client
        .post(endpoint)
        .bearer_auth(key)
        .multipart(form)
        .send()
        .await
        .with_context(|| format!("{} STT request failed", provider_name))?;

    let status = resp.status();
    let body_text = resp
        .text()
        .await
        .with_context(|| format!("failed reading {} STT response", provider_name))?;

    if !status.is_success() {
        let snippet: String = body_text.chars().take(280).collect();
        bail!("{} STT failed (HTTP {}): {}", provider_name, status.as_u16(), snippet);
    }

    let json: Value = serde_json::from_str(&body_text)
        .with_context(|| format!("{} STT returned invalid JSON", provider_name))?;
    let text = json
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    Ok(text)
}

/// Transcribe WAV audio bytes via Groq's Whisper endpoint (defaults to `whisper-large-v3-turbo`).
pub async fn transcribe_groq_whisper(
    api_key: &str,
    model: &str,
    wav_bytes: &[u8],
) -> Result<String> {
    let chosen_model = if model.trim().is_empty() {
        "whisper-large-v3-turbo"
    } else {
        model.trim()
    };
    transcribe_openai_compatible_audio(
        "Groq Whisper",
        "https://api.groq.com/openai/v1/audio/transcriptions",
        api_key,
        chosen_model,
        wav_bytes,
    )
    .await
}

/// Transcribe WAV audio bytes via Google Gemini `generateContent` with inline `audio/wav`.
pub async fn transcribe_gemini_audio(
    api_key: &str,
    model: &str,
    wav_bytes: &[u8],
) -> Result<String> {
    let key = api_key.trim();
    if key.is_empty() {
        bail!("Gemini API key is required for Gemini Voice-to-Text");
    }
    if wav_bytes.is_empty() {
        bail!("Audio buffer is empty");
    }

    let chosen_model = if model.trim().is_empty() {
        "gemini-3.8-flash"
    } else {
        model.trim()
    };

    let b64 = BASE64.encode(wav_bytes);
    let payload = json!({
        "contents": [
            {
                "role": "user",
                "parts": [
                    {
                        "inline_data": {
                            "mime_type": "audio/wav",
                            "data": b64
                        }
                    },
                    {
                        "text": "Transcribe this audio verbatim. Return only the spoken words with no extra commentary."
                    }
                ]
            }
        ]
    });

    let client = build_hardened_client()?;
    let (mut status, mut body_text) = send_gemini_stt(&client, key, chosen_model, &payload).await?;

    if status.as_u16() == 503 || status.as_u16() == 429 {
        for fallback_model in ["gemini-flash-latest", "gemini-2.5-flash"] {
            if fallback_model == chosen_model {
                continue;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let (next_status, next_body) =
                send_gemini_stt(&client, key, fallback_model, &payload).await?;
            status = next_status;
            body_text = next_body;
            if status.is_success() || (status.as_u16() != 503 && status.as_u16() != 429) {
                break;
            }
        }
    }

    if !status.is_success() {
        let snippet: String = body_text.chars().take(280).collect();
        bail!(
            "Gemini Voice-to-Text failed (HTTP {}): {}",
            status.as_u16(),
            snippet
        );
    }

    let json: Value =
        serde_json::from_str(&body_text).context("Gemini Voice-to-Text returned invalid JSON")?;
    let text = extract_gemini_text(&json)?;
    Ok(clean_transcript(&text))
}

async fn send_gemini_stt(
    client: &reqwest::Client,
    key: &str,
    model: &str,
    payload: &Value,
) -> Result<(reqwest::StatusCode, String)> {
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
        encode_path_segment(model)
    );
    let resp = client
        .post(&url)
        .header("x-goog-api-key", key)
        .json(payload)
        .send()
        .await
        .context("Gemini Voice-to-Text request failed")?;
    let status = resp.status();
    let body_text = resp
        .text()
        .await
        .context("failed reading Gemini Voice-to-Text response")?;
    Ok((status, body_text))
}

fn clean_transcript(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.starts_with("```") && s.ends_with("```") && s.len() >= 6 {
        let inner = s.trim_start_matches('`');
        let inner = inner.split_once('\n').map(|(_, rest)| rest).unwrap_or(inner);
        s = inner.trim_end_matches('`').trim().to_string();
    }
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        s = s[1..s.len() - 1].trim().to_string();
    }
    s
}

/// Order available STT backends: always Groq Whisper first, then Gemini Audio, then OpenAI Whisper.
pub fn order_stt_candidates(
    groq_key: Option<&str>,
    gemini_key: Option<&str>,
    openai_key: Option<&str>,
) -> Vec<(SttMode, String)> {
    let mut candidates = Vec::with_capacity(3);
    for (mode, maybe_key) in [
        (SttMode::GroqWhisper, groq_key),
        (SttMode::GeminiAudio, gemini_key),
        (SttMode::OpenAiWhisper, openai_key),
    ] {
        if let Some(key) = maybe_key {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                candidates.push((mode, trimmed.to_string()));
            }
        }
    }
    candidates
}

/// Return all configured STT backends and API keys from `SecretStore`,
/// always prioritizing `SttMode::GroqWhisper` first, then `SttMode::GeminiAudio`,
/// then `SttMode::OpenAiWhisper`.
pub fn auto_stt_candidates(_active_provider: ProviderKind) -> Vec<(SttMode, String)> {
    let read_key = |kind: ProviderKind| -> Option<String> {
        SecretStore::get_secret(&api_key_secret_name(kind))
            .ok()
            .flatten()
    };
    let groq = read_key(ProviderKind::Groq);
    let gemini = read_key(ProviderKind::Gemini);
    let openai = read_key(ProviderKind::OpenAi);
    order_stt_candidates(groq.as_deref(), gemini.as_deref(), openai.as_deref())
}

/// Automatically select the highest-priority STT backend and API key from `SecretStore`
/// (Groq Whisper -> Gemini Audio -> OpenAI Whisper).
pub fn auto_select_stt_backend(active_provider: ProviderKind) -> Option<(SttMode, String)> {
    auto_stt_candidates(active_provider).into_iter().next()
}

/// Transcribe WAV audio bytes via OpenAI's `/v1/audio/transcriptions` endpoint (`gpt-4o-mini-transcribe` or `whisper-1`).
pub async fn transcribe_openai_whisper(
    api_key: &str,
    model: &str,
    wav_bytes: &[u8],
) -> Result<String> {
    let chosen_model = if model.trim().is_empty() {
        "gpt-4o-mini-transcribe"
    } else {
        model.trim()
    };
    transcribe_openai_compatible_audio(
        "OpenAI Whisper",
        "https://api.openai.com/v1/audio/transcriptions",
        api_key,
        chosen_model,
        wav_bytes,
    )
    .await
}

/// Transcribe WAV audio bytes using a local STT CLI (`whisper-cli.exe` or `transcribe.exe`)
/// spawned with `CREATE_NO_WINDOW` (`0x08000000`).
pub async fn transcribe_local_cli(exe_path: &str, wav_bytes: &[u8]) -> Result<String> {
    let exe = exe_path.trim();
    if exe.is_empty() {
        bail!("Local STT executable path is empty");
    }
    if wav_bytes.is_empty() {
        bail!("Audio buffer is empty");
    }

    let temp_wav = std::env::temp_dir().join(format!("windive_stt_{}.wav", Uuid::new_v4()));
    tokio::fs::write(&temp_wav, wav_bytes)
        .await
        .with_context(|| format!("failed to write temp WAV to {}", temp_wav.display()))?;

    let mut cmd = tokio::process::Command::new(exe);
    cmd.arg("-f").arg(&temp_wav).arg("--no-timestamps");

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd.output().await;
    let _ = tokio::fs::remove_file(&temp_wav).await;

    let output = output.with_context(|| format!("failed to spawn local STT CLI '{}'", exe))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let snippet: String = stderr.chars().take(280).collect();
        bail!(
            "Local STT CLI exited with status {:?}: {}",
            output.status.code(),
            snippet
        );
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_empty_audio_or_key() {
        assert!(transcribe_groq_whisper("", "whisper-large-v3-turbo", b"RIFF").await.is_err());
        assert!(transcribe_groq_whisper("gsk_test", "", &[]).await.is_err());
        assert!(transcribe_gemini_audio("", "gemini-3.8-flash", b"RIFF").await.is_err());
        assert!(transcribe_gemini_audio("AIza_test", "", &[]).await.is_err());
        assert!(transcribe_openai_whisper("", "gpt-4o-mini-transcribe", b"RIFF").await.is_err());
        assert!(transcribe_openai_whisper("sk-test", "", &[]).await.is_err());
        assert!(transcribe_local_cli("", b"RIFF").await.is_err());
        assert!(transcribe_local_cli("whisper-cli.exe", &[]).await.is_err());
    }

    #[test]
    fn clean_transcript_strips_quotes_and_markdown() {
        assert_eq!(clean_transcript("  \"hello world\"  "), "hello world");
        assert_eq!(clean_transcript("```\nhello world\n```"), "hello world");
        assert_eq!(clean_transcript("'open notepad'"), "open notepad");
    }

    #[test]
    fn stt_candidates_always_prioritize_groq_over_gemini_and_openai() {
        let all = order_stt_candidates(Some(" gsk_1 "), Some("AIza_2"), Some("sk_3"));
        assert_eq!(
            all,
            vec![
                (SttMode::GroqWhisper, "gsk_1".to_string()),
                (SttMode::GeminiAudio, "AIza_2".to_string()),
                (SttMode::OpenAiWhisper, "sk_3".to_string()),
            ]
        );

        let no_groq = order_stt_candidates(Some("   "), Some("AIza_2"), Some("sk_3"));
        assert_eq!(
            no_groq,
            vec![
                (SttMode::GeminiAudio, "AIza_2".to_string()),
                (SttMode::OpenAiWhisper, "sk_3".to_string()),
            ]
        );
    }
}
