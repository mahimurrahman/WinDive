use crate::models::DesktopAction;

/// Parses instant local voice/text commands without calling an LLM.
pub struct LocalIntent;

impl LocalIntent {
    /// Attempt to parse `text` into one or more immediate [`DesktopAction`]s.
    ///
    /// Returns `None` when the input is not a recognized local command and should
    /// be routed to an LLM provider.
    pub fn parse(text: &str) -> Option<Vec<DesktopAction>> {
        let raw_trimmed = text.trim();
        if raw_trimmed.is_empty() || raw_trimmed.contains('?') {
            return None;
        }

        let trimmed = raw_trimmed
            .trim_end_matches(|c: char| matches!(c, '.' | '!' | '?'))
            .trim();

        if trimmed.is_empty() {
            return None;
        }

        let lower = trimmed.to_ascii_lowercase();
        if Self::is_screen_qa_or_inspection(&lower) {
            return None;
        }

        let shortcut = |keys: &[&str]| {
            Some(vec![DesktopAction::Shortcut {
                keys: keys.iter().map(|k| (*k).to_string()).collect(),
            }])
        };

        match lower.as_str() {
            "new tab" => return shortcut(&["ctrl", "t"]),
            "close tab" => return shortcut(&["ctrl", "w"]),
            "reload" | "refresh" => return shortcut(&["ctrl", "r"]),
            "go back" => return shortcut(&["alt", "left"]),
            "copy" => return shortcut(&["ctrl", "c"]),
            "paste" => return shortcut(&["ctrl", "v"]),
            "undo" => return shortcut(&["ctrl", "z"]),
            "save" => return shortcut(&["ctrl", "s"]),
            "zoom in" => return shortcut(&["ctrl", "+"]),
            "zoom out" => return shortcut(&["ctrl", "-"]),
            "stop listening" => {
                return Some(vec![DesktopAction::Respond {
                    text: "Stopped listening.".to_string(),
                }])
            }
            _ => {}
        }

        // "find <X> on this page" (exclude "find out ...")
        if lower.starts_with("find ")
            && !lower.starts_with("find out ")
            && lower.ends_with(" on this page")
        {
            let prefix_len = "find ".len();
            let suffix_len = " on this page".len();
            if trimmed.len() > prefix_len + suffix_len {
                let query = trimmed[prefix_len..trimmed.len() - suffix_len].trim();
                if !query.is_empty() {
                    return Some(vec![
                        DesktopAction::Shortcut {
                            keys: vec!["ctrl".to_string(), "f".to_string()],
                        },
                        DesktopAction::TypeText {
                            text: query.to_string(),
                        },
                    ]);
                }
            }
        }

        // "open <app>" (only simple app-launch requests, never multi-clause or Q&A)
        if lower.starts_with("open ") {
            let app = trimmed["open ".len()..].trim();
            let app_lower = app.to_ascii_lowercase();
            let is_compound = app_lower.contains(" and ")
                || app_lower.contains(" then ")
                || app_lower.contains(" to see ")
                || app_lower.contains(" to check ")
                || app_lower.contains(" what ")
                || app_lower.contains(" screen");
            if !app.is_empty() && !is_compound {
                return Some(vec![DesktopAction::OpenApp {
                    name: app.to_string(),
                }]);
            }
        }

        None
    }

    fn is_screen_qa_or_inspection(lower: &str) -> bool {
        const QUESTION_PREFIXES: &[&str] = &[
            "what ",
            "what's ",
            "whats ",
            "who ",
            "where ",
            "when ",
            "why ",
            "how ",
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
        if QUESTION_PREFIXES.iter().any(|p| lower.starts_with(p)) {
            return true;
        }

        const SCREEN_QA_PHRASES: &[&str] = &[
            "on my screen",
            "on the screen",
            "on screen",
            "what happened",
            "read the browser",
            "in the browser",
            "current screen",
            "visible on",
            "is showing",
            "happening on",
        ];
        SCREEN_QA_PHRASES.iter().any(|p| lower.contains(p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_shortcuts() {
        assert_eq!(
            LocalIntent::parse("New tab!"),
            Some(vec![DesktopAction::Shortcut {
                keys: vec!["ctrl".into(), "t".into()]
            }])
        );
        assert_eq!(
            LocalIntent::parse("close tab"),
            Some(vec![DesktopAction::Shortcut {
                keys: vec!["ctrl".into(), "w".into()]
            }])
        );
        assert_eq!(
            LocalIntent::parse("reload"),
            Some(vec![DesktopAction::Shortcut {
                keys: vec!["ctrl".into(), "r".into()]
            }])
        );
        assert_eq!(
            LocalIntent::parse("go back"),
            Some(vec![DesktopAction::Shortcut {
                keys: vec!["alt".into(), "left".into()]
            }])
        );
        assert_eq!(
            LocalIntent::parse("copy"),
            Some(vec![DesktopAction::Shortcut {
                keys: vec!["ctrl".into(), "c".into()]
            }])
        );
        assert_eq!(
            LocalIntent::parse("paste"),
            Some(vec![DesktopAction::Shortcut {
                keys: vec!["ctrl".into(), "v".into()]
            }])
        );
        assert_eq!(
            LocalIntent::parse("undo"),
            Some(vec![DesktopAction::Shortcut {
                keys: vec!["ctrl".into(), "z".into()]
            }])
        );
        assert_eq!(
            LocalIntent::parse("save"),
            Some(vec![DesktopAction::Shortcut {
                keys: vec!["ctrl".into(), "s".into()]
            }])
        );
        assert_eq!(
            LocalIntent::parse("zoom in"),
            Some(vec![DesktopAction::Shortcut {
                keys: vec!["ctrl".into(), "+".into()]
            }])
        );
        assert_eq!(
            LocalIntent::parse("zoom out"),
            Some(vec![DesktopAction::Shortcut {
                keys: vec!["ctrl".into(), "-".into()]
            }])
        );
    }

    #[test]
    fn parses_find_open_and_stop_listening() {
        assert_eq!(
            LocalIntent::parse("find Rustaceans on this page."),
            Some(vec![
                DesktopAction::Shortcut {
                    keys: vec!["ctrl".into(), "f".into()]
                },
                DesktopAction::TypeText {
                    text: "Rustaceans".into()
                }
            ])
        );
        assert_eq!(
            LocalIntent::parse("open Visual Studio Code"),
            Some(vec![DesktopAction::OpenApp {
                name: "Visual Studio Code".into()
            }])
        );
        assert_eq!(
            LocalIntent::parse("stop listening"),
            Some(vec![DesktopAction::Respond {
                text: "Stopped listening.".into()
            }])
        );
    }

    #[test]
    fn returns_none_for_general_and_screen_qa_queries() {
        assert_eq!(LocalIntent::parse("summarize my unread emails"), None);
        assert_eq!(LocalIntent::parse("   "), None);
        assert_eq!(LocalIntent::parse("what is on my screen?"), None);
        assert_eq!(LocalIntent::parse("what is on my screen"), None);
        assert_eq!(LocalIntent::parse("what happened"), None);
        assert_eq!(LocalIntent::parse("read the browser"), None);
        assert_eq!(
            LocalIntent::parse("find out what is on this page"),
            None
        );
        assert_eq!(
            LocalIntent::parse("open chrome and tell me what is on screen"),
            None
        );
        assert_eq!(
            LocalIntent::parse("open settings and check what happened"),
            None
        );
    }
}
