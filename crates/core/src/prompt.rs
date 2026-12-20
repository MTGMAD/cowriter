//! Builds the request sent to the language model.

/// Instruction for chat-tuned models. Small instruct models follow this far better
/// than a bare continuation prompt, and `clean_completion` removes what slips through.
pub const SYSTEM_PROMPT: &str = "You are an autocomplete engine inside a text field. \
Continue the user's text from exactly where it stops, the way the writer would. \
Reply with only the next few words: no quotes, no explanations, never repeat the text, \
never answer or respond to it. If the text stops in the middle of a word, finish that word first.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionRequest {
    pub system: String,
    pub prompt: String,
    /// Text sent to the model: everything before the caret up to the last word break.
    pub context: String,
    /// A word the caret sits at the end of, which the reply must start with.
    /// Empty when the text ends in whitespace or punctuation.
    pub partial: String,
    /// Everything before the caret (within `context_chars`), partial word included.
    /// Base models continue this directly.
    pub full_text: String,
    /// A sample of the user's own writing, placed before `full_text` for base
    /// models so they match the user's style. Changes rarely, so it stays cached.
    pub style_prefix: String,
    pub max_words: usize,
    pub max_tokens: u32,
}

/// Takes the last `max_chars` characters before the caret, cut at a char boundary.
pub fn tail(text: &str, max_chars: usize) -> &str {
    let count = text.chars().count();
    if count <= max_chars {
        return text;
    }
    let skip = count - max_chars;
    let start = text.char_indices().nth(skip).map(|(i, _)| i).unwrap_or(0);
    &text[start..]
}

/// Splits off a word the caret is touching: `"thanks fo"` gives `("thanks ", "fo")`.
/// The model sees only the first part, and its reply must begin with the second,
/// so Cowriter never has to guess whether the last word was finished.
pub fn split_partial(text: &str) -> (&str, &str) {
    let start = text
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '\'' || *c == '’' || *c == '-')
        .last()
        .map(|(i, _)| i)
        .unwrap_or(text.len());
    text.split_at(start)
}

pub fn build(
    text_before_caret: &str,
    context_chars: usize,
    max_words: usize,
    app_name: Option<&str>,
) -> CompletionRequest {
    let (stable, partial) = split_partial(tail(text_before_caret, context_chars));
    let context = stable.to_string();
    let mut prompt = String::new();
    if let Some(app) = app_name {
        prompt.push_str(&format!("(Typing in {app}.)\n"));
    }
    prompt.push_str("Continue this text:\n");
    prompt.push_str(&context);
    CompletionRequest {
        system: SYSTEM_PROMPT.to_string(),
        prompt,
        context,
        partial: partial.to_string(),
        full_text: format!("{stable}{partial}"),
        style_prefix: String::new(),
        max_words,
        // Roughly 1.5 tokens per word, plus slack for a partial word.
        max_tokens: (max_words as u32 * 2).max(8) + 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_is_char_safe() {
        assert_eq!(tail("héllo", 3), "llo");
        assert_eq!(tail("hi", 10), "hi");
        assert_eq!(tail("日本語テキスト", 2), "スト");
    }

    #[test]
    fn build_splits_partial_word() {
        let r = build("Dear Sam, thanks fo", 1500, 8, Some("Mail"));
        assert!(r.prompt.ends_with("thanks "));
        assert_eq!(r.context, "Dear Sam, thanks ");
        assert_eq!(r.partial, "fo");
        assert!(r.prompt.contains("Mail"));
        let r = build("Hello there. ", 1500, 8, None);
        assert_eq!(r.partial, "");
        assert_eq!(split_partial("it's"), ("", "it's"));
        assert_eq!(split_partial("end."), ("end.", ""));
    }
}
