//! The controller that sits between the OS layer and the model. It is driven by
//! two calls from the platform's main thread: `on_key` for every keystroke and
//! `tick` every few tens of milliseconds.

// Only the macOS layer drives the engine so far.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use cowriter_core::{clean_completion, clean_continuation, prompt, Config, Suggestion};
use cowriter_llm::Completer;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

/// A screen rectangle in top-left-origin screen coordinates, in points.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The font of the text just before the caret, so the suggestion can match it.
#[derive(Debug, Clone, PartialEq)]
pub struct FontHint {
    pub name: Option<String>,
    pub size: f64,
}

/// The focused text field, as the OS layer sees it.
#[derive(Debug, Clone)]
pub struct Field {
    /// Bundle id, executable name or app name used for per-app rules.
    pub app_id: String,
    pub app_name: Option<String>,
    /// Text before the caret (at most a few thousand characters).
    pub text_before_caret: String,
    /// Where the caret is drawn.
    pub caret: Rect,
    /// True for password fields: never read or suggest.
    pub secure: bool,
    /// True when text is selected; suggestions wait until it is not.
    pub has_selection: bool,
    /// True when more text follows the caret on its line (the user went back
    /// to edit): suggestions only show at the end of a line.
    pub mid_line: bool,
    pub font: Option<FontHint>,
}

/// What the OS layer must provide.
pub trait Platform {
    fn focused_field(&mut self) -> Option<Field>;
    fn show(&mut self, text: &str, caret: Rect, font: Option<&FontHint>);
    fn hide(&mut self);
    /// Types text into the focused app as if the user had typed it.
    fn type_text(&mut self, text: &str);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// Tab with no modifiers.
    Tab,
    /// Shift+Tab.
    ShiftTab,
    Escape,
    /// A key that typed these characters, with no command or control modifier.
    Text(String),
    /// Anything else: arrows, Return, Backspace, shortcuts, mouse clicks.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyAction {
    /// Let the key reach the app.
    PassThrough,
    /// Drop the key, and type this text instead (if any).
    Replace(Option<String>),
}

struct Shown {
    suggestion: Suggestion,
    app_id: String,
    /// Caret moved (by typing or accepting) and the overlay must be redrawn.
    needs_redraw: bool,
    /// Where the suggestion was last drawn.
    caret: Rect,
    /// Ticks spent waiting for the app to move its caret.
    waits: u8,
}

pub struct Engine {
    config: Config,
    shown: Option<Shown>,
    /// When the user last typed; a request is made `debounce_ms` after it.
    last_input: Option<Instant>,
    /// Incremented for every request; replies to older requests are ignored.
    generation: u64,
    /// The field context of the request in flight.
    pending: Option<(u64, String, String)>, // (generation, text_before_caret, app_id)
    requests: Sender<(u64, prompt::CompletionRequest)>,
    replies: Receiver<(u64, prompt::CompletionRequest, Result<String, String>)>,
    /// When we typed text ourselves; our own keystrokes must not reset things.
    paused_until: Option<Instant>,
    /// The backend is a base model that continues `full_text` directly.
    raw_continuation: bool,
    /// Sample of the user's writing (only used with base models).
    style: Option<crate::style::StyleMemory>,
}

impl Engine {
    pub fn new(config: Config) -> Result<Self, String> {
        let completer = cowriter_llm::from_config(&config.backend)?;
        let learn = config.learn_style;
        let mut engine = Self::with_completer(config, completer);
        if learn && engine.raw_continuation {
            engine.style = Some(crate::style::StyleMemory::load());
        }
        Ok(engine)
    }

    pub fn with_completer(config: Config, completer: Box<dyn Completer>) -> Self {
        let raw_continuation = completer.raw_continuation();
        let (req_tx, req_rx) = mpsc::channel::<(u64, prompt::CompletionRequest)>();
        let (rep_tx, rep_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("cowriter-model".into())
            .spawn(move || {
                while let Ok(mut job) = req_rx.recv() {
                    // Only the newest request matters.
                    while let Ok(newer) = req_rx.try_recv() {
                        job = newer;
                    }
                    let (gen, req) = job;
                    let started = Instant::now();
                    let result = completer.complete(&req);
                    log::debug!("model replied in {:?}: {:?}", started.elapsed(), result);
                    if rep_tx.send((gen, req, result)).is_err() {
                        break;
                    }
                }
            })
            .expect("spawn model thread");
        Self {
            config,
            shown: None,
            last_input: None,
            generation: 0,
            pending: None,
            requests: req_tx,
            replies: rep_rx,
            paused_until: None,
            raw_continuation,
            style: None,
        }
    }

    /// Called for every key press, before the app sees it.
    pub fn on_key(&mut self, key: Key, platform: &mut dyn Platform) -> KeyAction {
        if !self.config.enabled {
            return KeyAction::PassThrough;
        }
        match key {
            Key::Tab => self.accept(false, platform),
            Key::ShiftTab => self.accept(true, platform),
            Key::Escape => {
                if self.shown.is_some() {
                    self.clear(platform);
                    self.last_input = None; // stay quiet until the next keystroke
                    return KeyAction::Replace(None);
                }
                KeyAction::PassThrough
            }
            Key::Text(typed) => {
                let keep = match &mut self.shown {
                    Some(s) => {
                        let ok = s.suggestion.on_typed(&typed);
                        s.needs_redraw = ok;
                        s.waits = 0;
                        ok
                    }
                    None => false,
                };
                if keep {
                    // Hide until the app has drawn the typed letter, so the old
                    // suggestion never sits on top of it.
                    platform.hide();
                } else {
                    self.clear(platform);
                    self.last_input = Some(Instant::now());
                }
                KeyAction::PassThrough
            }
            Key::Other => {
                self.clear(platform);
                self.last_input = Some(Instant::now());
                KeyAction::PassThrough
            }
        }
    }

    fn accept(&mut self, all: bool, platform: &mut dyn Platform) -> KeyAction {
        let Some(shown) = &mut self.shown else {
            return KeyAction::PassThrough;
        };
        let text = if all {
            shown.suggestion.accept_all()
        } else {
            shown.suggestion.accept_word()
        };
        let Some(text) = text else {
            return KeyAction::PassThrough;
        };
        if shown.suggestion.is_empty() {
            self.clear(platform);
            // Offer the next part after a short pause.
            self.last_input = Some(Instant::now());
        } else {
            shown.needs_redraw = true;
            shown.waits = 0;
        }
        platform.hide();
        // Give the app a moment to apply the typed text before reading the caret again.
        self.paused_until = Some(Instant::now() + Duration::from_millis(40));
        KeyAction::Replace(Some(text))
    }

    fn clear(&mut self, platform: &mut dyn Platform) {
        if self.shown.take().is_some() {
            platform.hide();
        }
        // Any reply still in flight is now stale.
        self.generation += 1;
        self.pending = None;
    }

    /// Called every ~30 ms on the main thread.
    pub fn tick(&mut self, platform: &mut dyn Platform) {
        if !self.config.enabled {
            return;
        }
        if let Some(until) = self.paused_until {
            if Instant::now() < until {
                return;
            }
            self.paused_until = None;
        }

        // 1. Model replies.
        while let Ok((gen, req, result)) = self.replies.try_recv() {
            self.on_reply(gen, req, result, platform);
        }

        // 2. Redraw after typing along with, or accepting part of, a suggestion.
        if self.shown.as_ref().is_some_and(|s| s.needs_redraw) {
            self.redraw(platform);
        }

        // 3. Ask the model once the user pauses.
        let due = self
            .last_input
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(self.config.debounce_ms));
        if due && self.shown.is_none() {
            self.last_input = None;
            self.request(platform);
        }
    }

    fn usable_field(&self, platform: &mut dyn Platform) -> Option<Field> {
        let field = platform.focused_field()?;
        if field.secure
            || field.has_selection
            || field.mid_line
            || !self.config.apps.allows(&field.app_id)
        {
            return None;
        }
        Some(field)
    }

    fn request(&mut self, platform: &mut dyn Platform) {
        let Some(field) = self.usable_field(platform) else {
            return;
        };
        if field.text_before_caret.trim().chars().count() < self.config.min_context_chars {
            return;
        }
        // Only finish a sentence the user has started. Guessing a whole new
        // sentence from nothing is where small models make things up.
        if current_sentence(&field.text_before_caret)
            .trim()
            .chars()
            .count()
            < 2
        {
            return;
        }
        let mut req = prompt::build(
            &field.text_before_caret,
            self.config.context_chars,
            self.config.max_words,
            field.app_name.as_deref(),
        );
        if let Some(style) = &mut self.style {
            style.observe(&field.app_id, &field.text_before_caret);
            req.style_prefix = style.sample().to_string();
        }
        self.generation += 1;
        self.pending = Some((
            self.generation,
            field.text_before_caret.clone(),
            field.app_id.clone(),
        ));
        log::debug!(
            "requesting completion for {:?}",
            prompt::tail(&field.text_before_caret, 60)
        );
        let _ = self.requests.send((self.generation, req));
    }

    fn on_reply(
        &mut self,
        gen: u64,
        req: prompt::CompletionRequest,
        result: Result<String, String>,
        platform: &mut dyn Platform,
    ) {
        let Some((pending_gen, text_before, app_id)) = self.pending.clone() else {
            return;
        };
        if gen != pending_gen {
            return;
        }
        self.pending = None;
        let raw = match result {
            Ok(raw) => raw,
            Err(e) => {
                log::warn!("{e}");
                return;
            }
        };
        let cleaned = if self.raw_continuation {
            clean_continuation(&req.full_text, &raw, self.config.max_words)
        } else {
            clean_completion(&req.context, &req.partial, &raw, self.config.max_words)
        };
        let Some(text) = cleaned else {
            log::debug!("discarded reply {raw:?}");
            return;
        };
        // The user may have moved on while the model was thinking.
        let Some(field) = self.usable_field(platform) else {
            return;
        };
        if field.app_id != app_id || field.text_before_caret != text_before {
            return;
        }
        platform.show(&text, field.caret, field.font.as_ref());
        self.shown = Some(Shown {
            suggestion: Suggestion::new(text_before, text),
            app_id,
            needs_redraw: false,
            caret: field.caret,
            waits: 0,
        });
    }

    fn redraw(&mut self, platform: &mut dyn Platform) {
        let field = self.usable_field(platform);
        let Some(shown) = &mut self.shown else { return };
        match field {
            Some(f)
                if f.app_id == shown.app_id
                    && f.text_before_caret
                        .ends_with(&shown.suggestion.context_tail()) =>
            {
                // The app may report the new text before it moves the caret: wait
                // a few ticks for the caret, rather than draw over the text.
                let known = f.caret.h > 0.0;
                if known && f.caret == shown.caret && shown.waits < 6 {
                    shown.waits += 1;
                    return;
                }
                shown.needs_redraw = false;
                shown.caret = f.caret;
                platform.show(&shown.suggestion.remaining, f.caret, f.font.as_ref());
            }
            _ => self.clear(platform),
        }
    }
}

/// The text after the last sentence end or line break.
fn current_sentence(text: &str) -> &str {
    match text.rfind(['.', '!', '?', '\n', '\r']) {
        Some(i) => &text[i + 1..],
        None => text,
    }
}

trait ContextTail {
    fn context_tail(&self) -> String;
}

impl ContextTail for Suggestion {
    /// The last few characters the field should end with while this suggestion is valid.
    fn context_tail(&self) -> String {
        prompt::tail(&self.context, 24).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Canned(&'static str);
    impl Completer for Canned {
        fn complete(&self, _req: &prompt::CompletionRequest) -> Result<String, String> {
            Ok(self.0.to_string())
        }
    }

    /// A text field that applies typed text, and records the overlay.
    #[derive(Default)]
    struct FakeField {
        text: String,
        app: String,
        shown: Option<String>,
        mid_line: bool,
    }

    impl Platform for FakeField {
        fn focused_field(&mut self) -> Option<Field> {
            Some(Field {
                app_id: self.app.clone(),
                app_name: None,
                text_before_caret: self.text.clone(),
                // The caret moves along as text is typed.
                caret: Rect {
                    x: 10.0 + 7.0 * self.text.chars().count() as f64,
                    y: 10.0,
                    w: 0.0,
                    h: 16.0,
                },
                secure: false,
                has_selection: false,
                mid_line: self.mid_line,
                font: None,
            })
        }
        fn show(&mut self, text: &str, _caret: Rect, _font: Option<&FontHint>) {
            self.shown = Some(text.to_string());
        }
        fn hide(&mut self) {
            self.shown = None;
        }
        fn type_text(&mut self, text: &str) {
            self.text.push_str(text);
        }
    }

    fn type_key(engine: &mut Engine, field: &mut FakeField, s: &str) {
        let action = engine.on_key(Key::Text(s.into()), field);
        assert_eq!(action, KeyAction::PassThrough);
        field.text.push_str(s);
    }

    fn wait_for_suggestion(engine: &mut Engine, field: &mut FakeField) {
        for _ in 0..200 {
            engine.tick(field);
            if field.shown.is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no suggestion appeared");
    }

    fn engine(reply: &'static str) -> Engine {
        let config = Config {
            debounce_ms: 0,
            ..Config::default()
        };
        Engine::with_completer(config, Box::new(Canned(reply)))
    }

    #[test]
    fn suggest_type_along_and_accept() {
        let mut e = engine("for your help today");
        let mut f = FakeField {
            app: "com.apple.Notes".into(),
            ..Default::default()
        };
        for c in ["T", "h", "a", "n", "k", "s", " "] {
            type_key(&mut e, &mut f, c);
        }
        wait_for_suggestion(&mut e, &mut f);
        assert_eq!(f.shown.as_deref(), Some("for your help today"));

        // Typing the suggested letter keeps it.
        type_key(&mut e, &mut f, "f");
        e.tick(&mut f);
        assert_eq!(f.shown.as_deref(), Some("or your help today"));

        // Tab types the next word.
        let action = e.on_key(Key::Tab, &mut f);
        assert_eq!(action, KeyAction::Replace(Some("or".into())));
        f.type_text("or");
        std::thread::sleep(Duration::from_millis(50));
        e.tick(&mut f);
        assert_eq!(f.shown.as_deref(), Some(" your help today"));

        // Shift+Tab types the rest.
        assert_eq!(
            e.on_key(Key::ShiftTab, &mut f),
            KeyAction::Replace(Some(" your help today".into()))
        );
        assert_eq!(f.shown, None);
    }

    #[test]
    fn mismatch_and_escape_clear() {
        let mut e = engine("for your help");
        let mut f = FakeField {
            app: "com.apple.Notes".into(),
            ..Default::default()
        };
        type_key(&mut e, &mut f, "Thanks ");
        wait_for_suggestion(&mut e, &mut f);
        type_key(&mut e, &mut f, "x");
        assert_eq!(f.shown, None);

        f.text = "Thanks ".into();
        e.on_key(Key::Other, &mut f);
        wait_for_suggestion(&mut e, &mut f);
        assert_eq!(e.on_key(Key::Escape, &mut f), KeyAction::Replace(None));
        assert_eq!(f.shown, None);
        // Tab with nothing shown reaches the app.
        assert_eq!(e.on_key(Key::Tab, &mut f), KeyAction::PassThrough);
    }

    #[test]
    fn hides_while_the_app_draws_the_letter() {
        let mut e = engine("for your help today");
        let mut f = FakeField {
            app: "com.apple.Notes".into(),
            ..Default::default()
        };
        type_key(&mut e, &mut f, "Thanks ");
        wait_for_suggestion(&mut e, &mut f);
        // Hidden the moment a letter is typed, until the app has drawn it.
        e.on_key(Key::Text("f".into()), &mut f);
        assert_eq!(f.shown, None);
        f.text.push('f');
        e.tick(&mut f);
        assert_eq!(f.shown.as_deref(), Some("or your help today"));
    }

    #[test]
    fn nothing_when_editing_mid_line() {
        let mut e = engine("for your help");
        let mut f = FakeField {
            app: "com.apple.Notes".into(),
            mid_line: true,
            ..Default::default()
        };
        type_key(&mut e, &mut f, "Thanks ");
        for _ in 0..20 {
            e.tick(&mut f);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(f.shown, None);
    }

    #[test]
    fn sentence_starts() {
        assert_eq!(current_sentence("Hi. I am"), " I am");
        assert_eq!(current_sentence("Good Morning.\n"), "");
        assert_eq!(current_sentence("no end yet"), "no end yet");
    }

    #[test]
    fn nothing_after_a_sentence_ends() {
        let mut e = engine("I am a stranger");
        let mut f = FakeField {
            app: "com.apple.Notes".into(),
            ..Default::default()
        };
        type_key(&mut e, &mut f, "Good morning. ");
        for _ in 0..20 {
            e.tick(&mut f);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(f.shown, None);
    }

    #[test]
    fn nothing_on_an_empty_line() {
        let mut e = engine("I am a stranger");
        let mut f = FakeField {
            app: "com.apple.Notes".into(),
            text: "Hello, and Good Morning.\n".into(),
            ..Default::default()
        };
        e.on_key(Key::Other, &mut f); // Return
        for _ in 0..20 {
            e.tick(&mut f);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(f.shown, None);
    }

    #[test]
    fn blocked_apps_get_nothing() {
        let mut e = engine("for your help");
        let mut f = FakeField {
            app: "com.1password.1password".into(),
            ..Default::default()
        };
        type_key(&mut e, &mut f, "Thanks ");
        for _ in 0..20 {
            e.tick(&mut f);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(f.shown, None);
    }
}
