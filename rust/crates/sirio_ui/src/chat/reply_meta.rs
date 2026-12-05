//! What a chat reply's header says about it: when it began and which model answered.

use sirio_chat::ModelOption;

/// What a reply carries beside its text, for its header.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ReplyMeta {
    /// When the reply began; `None` for a reply restored from a chat saved without it.
    pub at: Option<chrono::DateTime<chrono::Local>>,
    /// The model that answered, as the header shows it.
    pub model: Option<String>,
}

/// The moment a header shows as its relative time ("2 min ago"), or `None` for one Ely's clock
/// cannot hold, which no reply has: such a header shows no time.
pub(crate) fn header_stamp(at: chrono::DateTime<chrono::Local>) -> Option<jiff::Timestamp> {
    jiff::Timestamp::from_second(at.timestamp()).ok()
}

/// The model a reply's header names: the one the agent said answered it, else the one the
/// chat has selected, by its name when the catalogue lists it. `None` when neither is known,
/// or the selection is only a placeholder ("default"): a name nobody chose is not shown.
pub(crate) fn reply_model(
    said: Option<&str>,
    selected: Option<&str>,
    options: &[ModelOption],
) -> Option<String> {
    if let Some(said) = said.filter(|said| !said.is_empty()) {
        return Some(said.to_string());
    }
    let selected = selected.filter(|selected| !selected.is_empty())?;
    if selected.eq_ignore_ascii_case("default") {
        return None;
    }
    match options.iter().find(|option| option.id == selected) {
        Some(option) if option.name.starts_with("Default") => None,
        Some(option) if !option.name.is_empty() => Some(option.name.clone()),
        _ => Some(selected.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opt(id: &str, name: &str) -> ModelOption {
        ModelOption {
            id: id.into(),
            name: name.into(),
            description: None,
        }
    }

    #[test]
    fn what_the_agent_said_wins_over_the_selection() {
        assert_eq!(
            reply_model(
                Some("claude-opus-5-5"),
                Some("sonnet"),
                &[opt("sonnet", "Sonnet")]
            ),
            Some("claude-opus-5-5".to_string())
        );
    }

    #[test]
    fn the_selection_is_shown_by_its_name() {
        assert_eq!(
            reply_model(None, Some("sonnet"), &[opt("sonnet", "Sonnet")]),
            Some("Sonnet".to_string())
        );
    }

    #[test]
    fn a_selection_the_catalogue_does_not_list_is_shown_as_its_id() {
        assert_eq!(
            reply_model(None, Some("gpt-6-luna"), &[]),
            Some("gpt-6-luna".to_string())
        );
    }

    #[test]
    fn a_placeholder_is_never_shown() {
        assert_eq!(reply_model(None, Some("default"), &[]), None);
        assert_eq!(reply_model(None, Some("Default"), &[]), None);
        assert_eq!(
            reply_model(None, Some("auto"), &[opt("auto", "Default (recommended)")]),
            None
        );
    }

    #[test]
    fn nothing_selected_and_nothing_said_shows_nothing() {
        // Never the agent's name: `Chat::selected_model_name` would say "Claude Code" here.
        assert_eq!(reply_model(None, None, &[]), None);
    }

    #[test]
    fn an_empty_said_or_selected_value_is_nothing() {
        assert_eq!(reply_model(Some(""), Some(""), &[]), None);
    }
}
