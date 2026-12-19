//! Turning a raw model reply into a suggestion, and keeping that suggestion
//! in step with what the user types or accepts.

/// Cleans a model reply into the text to show after the caret.
///
/// * `context` is the text the model saw (up to the last word break).
/// * `partial` is the word the caret touches; the reply must start with it.
///
/// Returns `None` when the reply is unusable.
pub fn clean_completion(
    context: &str,
    partial: &str,
    raw: &str,
    max_words: usize,
) -> Option<String> {
    let mut text = strip_think(raw);

    // One line only, without wrapping quotes or code fences.
    text = text.trim_start_matches(['\n', '\r']).to_string();
    if let Some(i) = text.find(['\n', '\r']) {
        text.truncate(i);
    }
    let lead_ws = text.len() - text.trim_start().len();
    let unquoted = text.trim().trim_matches(['"', '`', '“', '”']);
    let mut text = format!("{}{}", &text[..lead_ws], unquoted);

    // Small models sometimes repeat the end of the text before continuing.
    text = strip_echo(context, &text);

    if partial.is_empty() {
        // The caret follows whitespace or punctuation.
        if context.ends_with(char::is_whitespace) || context.is_empty() {
            text = text.trim_start().to_string();
        } else if !text.starts_with(char::is_whitespace) && text.starts_with(char::is_alphanumeric)
        {
            // After punctuation such as "," or ".", a new word needs a space.
            text.insert(0, ' ');
        }
    } else {
        // The reply has to finish the word the user is typing.
        let reply = text.trim_start();
        let rest = strip_prefix_ignore_case(reply, partial)?;
        text = rest.to_string();
    }

    let text = limit_words(&text, max_words);
    let text = text.trim_end();
    if text.trim().is_empty() {
        return None;
    }
    Some(text.to_string())
}

/// Cleans a reply from a base model that was given `full_text` as is and continued it.
/// A reply that starts with a letter finishes the word at the caret; one that starts
/// with a space begins a new word.
pub fn clean_continuation(full_text: &str, raw: &str, max_words: usize) -> Option<String> {
    let mut text = raw.split(['\n', '\r']).next().unwrap_or("").to_string();
    if full_text.ends_with(char::is_whitespace) || full_text.is_empty() {
        text = text.trim_start().to_string();
    }
    let text = limit_words(&text, max_words);
    let text = text.trim_end();
    if text.trim().is_empty() {
        return None;
    }
    Some(text.to_string())
}

fn strip_think(raw: &str) -> String {
    let mut out = raw.to_string();
    while let (Some(a), Some(b)) = (out.find("<think>"), out.find("</think>")) {
        if b < a {
            break;
        }
        out.replace_range(a..b + "</think>".len(), "");
    }
    out
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let mut t = text.char_indices();
    for p in prefix.chars() {
        let (_, c) = t.next()?;
        if !c.to_lowercase().eq(p.to_lowercase()) {
            return None;
        }
    }
    let idx = t.next().map(|(i, _)| i).unwrap_or(text.len());
    Some(&text[idx..])
}

/// Removes a copy of the context's ending from the start of `reply`.
fn strip_echo(context: &str, reply: &str) -> String {
    let ctx = context.trim_end();
    let r = reply.trim_start();
    // Longest suffix of the context, at least 12 chars, that the reply starts with.
    let mut best = 0;
    for (i, _) in ctx.char_indices() {
        let suffix = &ctx[i..];
        if suffix.len() >= 12 && r.starts_with(suffix) {
            best = suffix.len();
            break;
        }
    }
    if best > 0 {
        r[best..].to_string()
    } else {
        reply.to_string()
    }
}

/// Keeps at most `max_words` words and stops after the first sentence end.
fn limit_words(text: &str, max_words: usize) -> String {
    let mut out = String::new();
    let mut words = 0;
    let mut in_word = false;
    for c in text.chars() {
        if c.is_whitespace() {
            if in_word {
                in_word = false;
                if words >= max_words {
                    break;
                }
            }
        } else if !in_word {
            in_word = true;
            words += 1;
            if words > max_words {
                break;
            }
        }
        out.push(c);
        if matches!(c, '.' | '!' | '?') && words > 0 {
            break;
        }
    }
    out
}

/// Splits `"  quick brown fox"` into `("  quick", " brown fox")`.
pub fn split_next_word(text: &str) -> (&str, &str) {
    let lead = text.len() - text.trim_start().len();
    let after = &text[lead..];
    let word_len = after.find(char::is_whitespace).unwrap_or(after.len());
    text.split_at(lead + word_len)
}

/// A suggestion on screen, and the text before the caret it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// Text before the caret when the suggestion was made, kept current as the user types.
    pub context: String,
    /// What is still shown after the caret.
    pub remaining: String,
}

impl Suggestion {
    pub fn new(context: String, text: String) -> Self {
        Self {
            context,
            remaining: text,
        }
    }

    /// The user typed `typed`. Returns true if the suggestion still fits, so it can
    /// stay on screen without asking the model again.
    pub fn on_typed(&mut self, typed: &str) -> bool {
        if typed.is_empty() {
            return true;
        }
        match self.remaining.strip_prefix(typed) {
            Some(rest) if !rest.trim().is_empty() => {
                self.remaining = rest.to_string();
                self.context.push_str(typed);
                true
            }
            _ => false,
        }
    }

    /// Accepts the next word. Returns the text to type, or `None` if nothing is left.
    pub fn accept_word(&mut self) -> Option<String> {
        let (word, rest) = split_next_word(&self.remaining);
        if word.is_empty() {
            return None;
        }
        let word = word.to_string();
        self.context.push_str(&word);
        self.remaining = rest.to_string();
        Some(word)
    }

    /// Accepts everything that is left.
    pub fn accept_all(&mut self) -> Option<String> {
        if self.remaining.is_empty() {
            return None;
        }
        let all = std::mem::take(&mut self.remaining);
        self.context.push_str(&all);
        Some(all)
    }

    pub fn is_empty(&self) -> bool {
        self.remaining.trim().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_space() {
        assert_eq!(
            clean_completion("Thanks for ", "", "your help with this", 8).as_deref(),
            Some("your help with this")
        );
        assert_eq!(
            clean_completion("Thanks for ", "", " \"your help.\" And more", 8).as_deref(),
            Some("your help.")
        );
    }

    #[test]
    fn finishes_partial_word() {
        assert_eq!(
            clean_completion("Thanks ", "fo", "for your help", 8).as_deref(),
            Some("r your help")
        );
        assert_eq!(
            clean_completion("Thanks ", "for", "For your help", 8).as_deref(),
            Some(" your help")
        );
        assert_eq!(clean_completion("Thanks ", "fo", "so much", 8), None);
    }

    #[test]
    fn after_punctuation() {
        assert_eq!(
            clean_completion("Hi Sam,", "", "hope you are well", 8).as_deref(),
            Some(" hope you are well")
        );
    }

    #[test]
    fn strips_think_and_lines() {
        assert_eq!(
            clean_completion("I am ", "", "<think>hmm</think>going home\nsecond", 8).as_deref(),
            Some("going home")
        );
    }

    #[test]
    fn strips_echo() {
        let ctx = "The meeting is scheduled for ";
        assert_eq!(
            clean_completion(ctx, "", "is scheduled for Monday at noon", 8).as_deref(),
            Some("Monday at noon")
        );
    }

    #[test]
    fn limits_words() {
        assert_eq!(
            clean_completion("", "", "one two three four five", 3).as_deref(),
            Some("one two three")
        );
    }

    #[test]
    fn suggestion_flow() {
        let mut s = Suggestion::new("Thanks ".into(), "for your help".into());
        assert!(s.on_typed("f"));
        assert_eq!(s.remaining, "or your help");
        assert_eq!(s.accept_word().as_deref(), Some("or"));
        assert_eq!(s.accept_word().as_deref(), Some(" your"));
        assert_eq!(s.context, "Thanks for your");
        assert!(!s.on_typed("x"));
        assert_eq!(s.accept_all().as_deref(), Some(" help"));
        assert!(s.is_empty());
    }

    #[test]
    fn base_model_continuation() {
        assert_eq!(
            clean_continuation("next Tues", "day at 3pm. Then", 8).as_deref(),
            Some("day at 3pm.")
        );
        assert_eq!(
            clean_continuation("Thanks for", " your help\nmore", 8).as_deref(),
            Some(" your help")
        );
        assert_eq!(
            clean_continuation("Thanks for ", " your help", 8).as_deref(),
            Some("your help")
        );
        assert_eq!(clean_continuation("Hi", "\n\nDear", 8), None);
    }

    #[test]
    fn split_word() {
        assert_eq!(split_next_word("  quick brown"), ("  quick", " brown"));
        assert_eq!(split_next_word("end"), ("end", ""));
    }
}
