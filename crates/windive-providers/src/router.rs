use anyhow::{anyhow, Result};
use uuid::Uuid;
use windive_core::{
    build_decision_prompt, parse_step_decision, DesktopAction, LocalIntent, PendingAction,
    RiskLevel, SafetyPolicy, StepDecision, TurnRequest, TurnResponse,
};
use windive_windows::secrets::SecretStore;

use crate::cli_acp::run_cli_or_acp_turn;
use crate::direct_api::{api_key_secret_name, DirectApiClient};

pub struct ProviderRouter;

impl ProviderRouter {
    /// Execute a single autonomous step (or local intent fast-path on `step_index == 0`),
    /// returning `(decision, provider_used, model_used, local_only)`.
    pub async fn execute_step(
        req: &TurnRequest,
        custom_acp_cmd: Option<&str>,
    ) -> Result<(StepDecision, String, String, bool)> {
        if should_try_local_intent(req) {
            if let Some(local_actions) = LocalIntent::parse(&req.prompt) {
                let decision = StepDecision {
                    status_label: "Executed local command".to_string(),
                    message: "Executed local command.".to_string(),
                    actions: local_actions,
                    annotations: Vec::new(),
                    needs_verification: false,
                    done: true,
                };
                return Ok((decision, "local".to_string(), "intent".to_string(), true));
            }
        }

        let (raw_output, model) = call_provider_raw(req, custom_acp_cmd).await?;
        let decision = parse_step_decision(&raw_output);
        Ok((
            decision,
            req.provider.display_name().to_string(),
            model,
            false,
        ))
    }

    /// Execute a user turn through local intent fast-path, direct API, or CLI/ACP,
    /// then evaluate `SafetyPolicy` on every returned action.
    pub async fn execute_turn(
        req: &TurnRequest,
        custom_acp_cmd: Option<&str>,
    ) -> Result<TurnResponse> {
        let (decision, provider_used, model_used, local_only) =
            Self::execute_step(req, custom_acp_cmd).await?;
        let ground_truth_summary = summarize_ground_truth(req);
        Ok(build_turn_response(
            decision.message,
            decision.actions,
            provider_used,
            model_used,
            local_only,
            ground_truth_summary,
        ))
    }
}

fn is_screen_or_browser_qa_query(prompt: &str) -> bool {
    let trimmed = prompt.trim();
    if trimmed.is_empty() || trimmed.contains('?') {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    const QA_PREFIXES: &[&str] = &[
        "what ",
        "what's ",
        "whats ",
        "which ",
        "who ",
        "where ",
        "when ",
        "why ",
        "how ",
        "find out ",
        "is there ",
        "are there ",
        "can you ",
        "could you ",
        "would you ",
        "tell me ",
        "explain ",
        "describe ",
        "summarize ",
        "read ",
        "inspect ",
        "look at ",
        "check ",
    ];
    if QA_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    const QA_PHRASES: &[&str] = &[
        "on my screen",
        "on the screen",
        "on screen",
        "what happened",
        "what is ",
        "what's ",
        "which button",
        "read the browser",
        "in the browser",
        "current screen",
        "visible on",
        "is showing",
        "happening on",
    ];
    QA_PHRASES.iter().any(|p| lower.contains(p))
}

fn should_try_local_intent(req: &TurnRequest) -> bool {
    req.step_index == 0 && !is_screen_or_browser_qa_query(&req.prompt)
}

/// Build a concise deterministic summary of observed window, browser, UIA, and action-outcome
/// ground truth attached to a [`TurnRequest`].
pub fn summarize_ground_truth(req: &TurnRequest) -> Option<String> {
    let mut parts = Vec::new();

    match (
        req.active_window_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        req.active_process
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    ) {
        (Some(title), Some(proc_name)) => parts.push(format!("Window: \"{title}\" ({proc_name})")),
        (Some(title), None) => parts.push(format!("Window: \"{title}\"")),
        (None, Some(proc_name)) => parts.push(format!("Process: {proc_name}")),
        (None, None) => {}
    }

    if let Some(browser) = req.browser_context.as_ref().filter(|b| b.is_browser) {
        let mut b_parts = Vec::new();
        if let Some(name) = browser.browser_name.as_deref().filter(|s| !s.trim().is_empty()) {
            b_parts.push(name.trim().to_string());
        } else {
            b_parts.push("Browser".to_string());
        }
        if let Some(title) = browser.page_title.as_deref().filter(|s| !s.trim().is_empty()) {
            b_parts.push(format!("\"{}\"", title.trim()));
        }
        if let Some(url) = browser.url.as_deref().filter(|s| !s.trim().is_empty()) {
            b_parts.push(url.trim().to_string());
        }
        b_parts.push(format!("{} interactive", browser.interactive_count));
        parts.push(format!("Browser: {}", b_parts.join(" | ")));
    }

    if !req.ui_elements.is_empty() {
        parts.push(format!("UIA: {} elements", req.ui_elements.len()));
    } else if let Some(tree) = req.ui_tree.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let line_count = tree.lines().filter(|l| !l.trim().is_empty()).count();
        parts.push(format!("UIA tree: {line_count} lines"));
    }

    if !req.previous_outcomes.is_empty() {
        let ok_count = req.previous_outcomes.iter().filter(|o| o.succeeded).count();
        let fail_count = req.previous_outcomes.len() - ok_count;
        if let Some(last) = req.previous_outcomes.last() {
            let status = if last.succeeded { "OK" } else { "FAILED" };
            parts.push(format!(
                "Outcomes: {ok_count} ok, {fail_count} failed (last: [{status}] {})",
                last.action_label
            ));
        }
    }

    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" | "))
    }
}

async fn call_provider_raw(
    req: &TurnRequest,
    custom_acp_cmd: Option<&str>,
) -> Result<(String, String)> {
    let system_prompt = build_decision_prompt(req);
    let model = req
        .model
        .clone()
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| req.provider.default_model().to_string());

    let raw_output = if req.provider.is_direct_api() {
        let secret_name = api_key_secret_name(req.provider);
        let api_key = SecretStore::get_secret(&secret_name)?
            .filter(|k| !k.trim().is_empty())
            .ok_or_else(|| {
                anyhow!(
                    "{} is not connected yet. Add your API key in Agent settings.",
                    req.provider.display_name()
                )
            })?;

        let client = DirectApiClient::new()?;
        client
            .send_turn(req, &api_key, &model, &system_prompt)
            .await?
    } else {
        run_cli_or_acp_turn(req, custom_acp_cmd).await?
    };

    Ok((raw_output, model))
}

fn build_turn_response(
    mut message: String,
    actions: Vec<DesktopAction>,
    provider_used: String,
    model_used: String,
    local_only: bool,
    ground_truth_summary: Option<String>,
) -> TurnResponse {
    if message.trim().is_empty() {
        if let Some(reply_text) = actions.iter().find_map(|action| match action {
            DesktopAction::Respond { text } if !text.trim().is_empty() => {
                Some(text.trim().to_string())
            }
            _ => None,
        }) {
            message = reply_text;
        }
    }

    let mut safe_actions = Vec::with_capacity(actions.len());
    let mut pending_confirmation: Option<PendingAction> = None;

    for action in actions {
        let risk = SafetyPolicy::evaluate(&action);
        if risk == RiskLevel::RequiresConfirmation && pending_confirmation.is_none() {
            pending_confirmation = Some(PendingAction {
                id: Uuid::new_v4().to_string(),
                summary: SafetyPolicy::describe_risk(&action),
                action,
                risk,
            });
        } else {
            safe_actions.push(action);
        }
    }

    TurnResponse {
        id: Uuid::new_v4().to_string(),
        message,
        actions: safe_actions,
        pending_confirmation,
        provider_used,
        model_used,
        local_only,
        ground_truth_summary,
        blocked_by_permission: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windive_core::{ActionOutcome, BrowserContext, ProviderKind, UiElementInfo};

    #[tokio::test]
    async fn local_intent_fast_path_skips_network() {
        let req = TurnRequest {
            prompt: "new tab".to_string(),
            provider: ProviderKind::Groq,
            ..Default::default()
        };
        let (decision, provider, model, local_only) =
            ProviderRouter::execute_step(&req, None).await.unwrap();
        assert!(local_only);
        assert_eq!(provider, "local");
        assert_eq!(model, "intent");
        assert!(decision.done);
        assert!(!decision.needs_verification);
        assert!(!decision.actions.is_empty());

        let resp = ProviderRouter::execute_turn(&req, None).await.unwrap();
        assert!(resp.local_only);
        assert_eq!(resp.provider_used, "local");
        assert!(!resp.actions.is_empty());
        assert!(resp.pending_confirmation.is_none());
        assert!(resp.ground_truth_summary.is_none());
        assert!(resp.blocked_by_permission.is_none());
    }

    #[tokio::test]
    async fn screen_and_browser_qa_queries_bypass_local_intent() {
        let qa_prompts = [
            "what is on my screen?",
            "what is on my screen",
            "what happened?",
            "what happened",
            "which button should I click?",
            "which button should I click",
            "read the browser",
            "what is open in the browser",
            "open chrome and tell me what is on screen",
            "find out what is on this page",
        ];

        for prompt in qa_prompts {
            let req = TurnRequest {
                prompt: prompt.to_string(),
                provider: ProviderKind::Acp,
                ..Default::default()
            };
            assert!(
                !should_try_local_intent(&req),
                "Q&A query must bypass LocalIntent: {prompt}"
            );
            assert!(
                LocalIntent::parse(prompt).is_none(),
                "LocalIntent::parse should return None for: {prompt}"
            );

            // Use a non-existent custom ACP command so execute_step proves it routed past LocalIntent
            // without hitting the network or Credential Manager.
            let err = ProviderRouter::execute_step(&req, Some("windive_missing_acp_cmd_for_test"))
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains("not found"),
                "expected provider routing error for '{prompt}', got: {err}"
            );
        }
    }

    #[test]
    fn safety_policy_gates_destructive_text_and_initializes_response_fields() {
        let resp = build_turn_response(
            "Running command".to_string(),
            vec![DesktopAction::TypeText {
                text: "rm -rf /tmp/test".to_string(),
            }],
            "Groq".to_string(),
            "openai/gpt-oss-120b".to_string(),
            false,
            Some("Window: \"Terminal\" (wt.exe)".to_string()),
        );
        assert!(resp.actions.is_empty());
        assert!(resp.pending_confirmation.is_some());
        assert_eq!(
            resp.ground_truth_summary.as_deref(),
            Some("Window: \"Terminal\" (wt.exe)")
        );
        assert!(resp.blocked_by_permission.is_none());

        let respond_resp = build_turn_response(
            String::new(),
            vec![DesktopAction::Respond {
                text: "Edge shows GitHub with a Submit button.".to_string(),
            }],
            "Gemini".to_string(),
            "gemini-3.8-flash".to_string(),
            false,
            None,
        );
        assert_eq!(
            respond_resp.message,
            "Edge shows GitHub with a Submit button."
        );
    }

    #[test]
    fn summarize_ground_truth_includes_window_browser_uia_and_outcomes() {
        let req = TurnRequest {
            prompt: "what happened?".to_string(),
            active_window_title: Some("GitHub - Edge".to_string()),
            active_process: Some("msedge.exe".to_string()),
            browser_context: Some(BrowserContext {
                is_browser: true,
                browser_name: Some("Microsoft Edge".to_string()),
                page_title: Some("WinDive Repo".to_string()),
                url: Some("https://github.com/trycua/cua".to_string()),
                interactive_count: 12,
            }),
            ui_elements: vec![UiElementInfo {
                index: 0,
                control_type: "Button".to_string(),
                name: "Sign in".to_string(),
                ..Default::default()
            }],
            previous_outcomes: vec![ActionOutcome {
                action_label: "Click (400, 200)".to_string(),
                succeeded: true,
                detail: "OK".to_string(),
            }],
            ..Default::default()
        };

        let summary = summarize_ground_truth(&req).expect("summary should be populated");
        assert!(summary.contains("GitHub - Edge"));
        assert!(summary.contains("msedge.exe"));
        assert!(summary.contains("Microsoft Edge"));
        assert!(summary.contains("https://github.com/trycua/cua"));
        assert!(summary.contains("UIA: 1 elements"));
        assert!(summary.contains("1 ok, 0 failed"));
        assert!(summary.contains("Click (400, 200)"));
    }
}
