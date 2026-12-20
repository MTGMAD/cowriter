//! A private sample of the user's own writing, kept on this computer only.
//!
//! When the user leaves a text field, the last part of what they wrote there is
//! added to the sample. The sample is placed before the text being completed,
//! so the model picks up the user's tone, names and phrases. It changes only
//! when a field is left, so the model's cache of it stays valid while typing.
//! Password fields and blocked apps are never read, so they never reach it.

use std::path::PathBuf;

/// Longest sample kept, in characters.
const SAMPLE_CHARS: usize = 2000;
/// Characters taken from the end of each field.
const SNIPPET_CHARS: usize = 600;
/// Fields with less than this are not worth learning from.
const MIN_SNIPPET_CHARS: usize = 40;

pub struct StyleMemory {
    path: Option<PathBuf>,
    sample: String,
    /// The field being typed in: (app, text before the caret).
    current: Option<(String, String)>,
}

impl StyleMemory {
    pub fn load() -> Self {
        let path = dirs::data_dir().map(|d| d.join("cowriter").join("style.txt"));
        let sample = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        Self {
            path,
            sample,
            current: None,
        }
    }

    #[cfg(test)]
    fn in_memory() -> Self {
        Self {
            path: None,
            sample: String::new(),
            current: None,
        }
    }

    pub fn sample(&self) -> &str {
        &self.sample
    }

    /// Called with the focused field before each suggestion.
    pub fn observe(&mut self, app_id: &str, text: &str) {
        if let Some((app, old)) = &self.current {
            let same_field = app == app_id && same_start(old, text);
            if !same_field {
                let old = old.clone();
                self.add(&old);
            }
        }
        self.current = Some((app_id.to_string(), text.to_string()));
    }

    fn add(&mut self, text: &str) {
        let snippet = cowriter_core::prompt::tail(text.trim(), SNIPPET_CHARS).trim();
        if snippet.chars().count() < MIN_SNIPPET_CHARS || self.sample.contains(snippet) {
            return;
        }
        if !self.sample.is_empty() {
            self.sample.push_str("\n\n");
        }
        self.sample.push_str(snippet);
        // Drop the oldest snippets, whole, to stay under the limit.
        while self.sample.chars().count() > SAMPLE_CHARS {
            match self.sample.find("\n\n") {
                Some(i) => {
                    self.sample.drain(..i + 2);
                }
                None => {
                    self.sample =
                        cowriter_core::prompt::tail(&self.sample, SAMPLE_CHARS).to_string();
                }
            }
        }
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if std::fs::write(path, &self.sample).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
}

/// Two snapshots belong to the same field if their first 24 characters match.
fn same_start(a: &str, b: &str) -> bool {
    let a: String = a.chars().take(24).collect();
    let b: String = b.chars().take(24).collect();
    let n = a.chars().count().min(b.chars().count());
    a.chars().take(n).eq(b.chars().take(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_when_leaving_a_field() {
        let mut m = StyleMemory::in_memory();
        let email = "Hey Priya, quick one: can we push the sync to Thursday? Cheers, Andrew";
        m.observe("com.apple.mail", "Hey Priya, quick");
        m.observe("com.apple.mail", email);
        assert_eq!(m.sample(), "");
        m.observe("com.apple.Notes", "Groceries");
        assert_eq!(m.sample(), email);
        // Short fields are ignored, and nothing is added twice.
        m.observe("com.apple.mail", "ok");
        m.observe("com.apple.mail", email);
        m.observe("com.apple.Notes", "x");
        assert_eq!(m.sample(), email);
    }

    #[test]
    fn keeps_the_newest_writing() {
        let mut m = StyleMemory::in_memory();
        for i in 0..20 {
            let text = format!(
                "Note number {i}: {}",
                "lorem ipsum dolor sit amet ".repeat(6)
            );
            m.observe(&format!("app{i}"), &text);
        }
        assert!(m.sample().chars().count() <= SAMPLE_CHARS);
        assert!(m.sample().contains("Note number 18"));
        assert!(!m.sample().contains("Note number 0:"));
    }
}
