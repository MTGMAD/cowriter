//! Linux (GNOME, Wayland or X11): Cowriter as an IBus input-method engine.
//!
//! On Wayland no app may read another app's text or watch the keyboard, but the
//! input method may: every key goes through it first, the app tells it the text
//! around the cursor, and it can show text inline (as "preedit") and insert text.
//! So Cowriter registers with IBus as an input source. When it is the active
//! source, it passes every key through to the app, shows the suggestion inline
//! after the cursor, and takes Tab / Shift+Tab / Esc while a suggestion shows.

use crate::engine::{Engine, Field, FontHint, Key, KeyAction, Platform, Rect};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::interface;
use zbus::object_server::{ObjectServer, SignalEmitter};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, StructureBuilder, Value};

pub const BUS_NAME: &str = "org.freedesktop.IBus.Cowriter";
pub const ENGINE_NAME: &str = "cowriter";
const ENGINE_IFACE: &str = "org.freedesktop.IBus.Engine";

// X keysyms and modifier bits used by IBus.
const KEY_TAB: u32 = 0xff09;
const KEY_ISO_LEFT_TAB: u32 = 0xfe20;
const KEY_ESCAPE: u32 = 0xff1b;
const SHIFT_MASK: u32 = 1 << 0;
const CONTROL_MASK: u32 = 1 << 2;
const MOD1_MASK: u32 = 1 << 3; // Alt
const SUPER_MASK: u32 = 1 << 26;
const META_MASK: u32 = 1 << 28;
const RELEASE_MASK: u32 = 1 << 30;

// Input purposes and hints (shared by GTK, Qt and IBus).
const PURPOSE_PASSWORD: u32 = 8;
const PURPOSE_PIN: u32 = 9;
const PURPOSE_TERMINAL: u32 = 10;
const HINT_PRIVATE: u32 = 1 << 11;

// IBus attribute types for preedit styling.
const ATTR_UNDERLINE: u32 = 1;
const ATTR_FOREGROUND: u32 = 2;
const UNDERLINE_NONE: u32 = 0;
const SUGGESTION_GRAY: u32 = 0x8a8a8a;
const PREEDIT_MODE_CLEAR: u32 = 0;

/// What the engine wants to send to the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Preedit(String),
    HidePreedit,
    Commit(String),
    RequireSurroundingText,
}

/// The state IBus tells us about the focused field.
#[derive(Default)]
pub struct IbusPlatform {
    focused: bool,
    /// Text before the cursor, from SetSurroundingText.
    text_before: Option<String>,
    has_selection: bool,
    /// Text follows the cursor on its line.
    mid_line: bool,
    purpose: u32,
    hints: u32,
    out: Vec<Out>,
}

impl Platform for IbusPlatform {
    fn focused_field(&mut self) -> Option<Field> {
        if !self.focused {
            return None;
        }
        let text = self.text_before.clone()?;
        let app_id = if self.purpose == PURPOSE_TERMINAL {
            "terminal"
        } else {
            "wayland"
        };
        Some(Field {
            app_id: app_id.into(),
            app_name: None,
            text_before_caret: text,
            caret: Rect::default(),
            secure: matches!(self.purpose, PURPOSE_PASSWORD | PURPOSE_PIN)
                || self.hints & HINT_PRIVATE != 0,
            has_selection: self.has_selection,
            mid_line: self.mid_line,
            font: None,
        })
    }

    fn show(&mut self, text: &str, _caret: Rect, _font: Option<&FontHint>) {
        self.out.push(Out::Preedit(text.to_string()));
    }

    fn hide(&mut self) {
        self.out.push(Out::HidePreedit);
    }

    fn type_text(&mut self, text: &str) {
        // Assume the app inserts it; SetSurroundingText corrects us if not.
        if let Some(before) = &mut self.text_before {
            before.push_str(text);
        }
        self.out.push(Out::Commit(text.to_string()));
    }
}

/// Engine and platform together, shared by D-Bus handlers and the tick thread.
pub struct Shared {
    /// None while the model is still loading.
    pub engine: Option<Engine>,
    pub platform: IbusPlatform,
    /// The engine object IBus is talking to, for signals.
    pub active_path: Option<OwnedObjectPath>,
    /// Tab presses we consumed, so their key releases are consumed too.
    swallowed_release: Option<u32>,
}

type SharedRef = Arc<Mutex<Shared>>;

/// Turns an IBus key event into a Cowriter key. `None` for key releases.
pub fn classify(keyval: u32, state: u32) -> Option<Key> {
    if state & RELEASE_MASK != 0 {
        return None;
    }
    let shortcut = state & (CONTROL_MASK | MOD1_MASK | SUPER_MASK | META_MASK) != 0;
    Some(match keyval {
        KEY_TAB if !shortcut => {
            if state & SHIFT_MASK != 0 {
                Key::ShiftTab
            } else {
                Key::Tab
            }
        }
        KEY_ISO_LEFT_TAB if !shortcut => Key::ShiftTab,
        KEY_ESCAPE => Key::Escape,
        _ if shortcut => Key::Other,
        _ => match keysym_char(keyval) {
            Some(c) if !c.is_control() => Key::Text(c.to_string()),
            _ => Key::Other,
        },
    })
}

/// The character a keysym types, for Latin-1 and Unicode keysyms.
fn keysym_char(keyval: u32) -> Option<char> {
    match keyval {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(keyval),
        0x0100_0000..=0x0110_ffff => char::from_u32(keyval - 0x0100_0000),
        _ => None,
    }
}

/// An IBusText: `("IBusText", {}, text, <IBusAttrList>)`, optionally styled as a gray, un-underlined suggestion.
pub fn ibus_text(text: &str, suggestion: bool) -> Value<'static> {
    let len = text.chars().count() as u32;
    let mut attrs: Vec<Value<'static>> = Vec::new();
    if suggestion && len > 0 {
        for (kind, value) in [
            (ATTR_FOREGROUND, SUGGESTION_GRAY),
            (ATTR_UNDERLINE, UNDERLINE_NONE),
        ] {
            let attr = StructureBuilder::new()
                .add_field("IBusAttribute".to_string())
                .add_field(HashMap::<String, Value>::new())
                .add_field(kind)
                .add_field(value)
                .add_field(0u32)
                .add_field(len)
                .build()
                .expect("attribute");
            attrs.push(Value::from(attr));
        }
    }
    let attr_list = StructureBuilder::new()
        .add_field("IBusAttrList".to_string())
        .add_field(HashMap::<String, Value>::new())
        .add_field(attrs)
        .build()
        .expect("attr list");
    let text = StructureBuilder::new()
        .add_field("IBusText".to_string())
        .add_field(HashMap::<String, Value>::new())
        .add_field(text.to_string())
        .append_field(Value::Value(Box::new(Value::from(attr_list))))
        .build()
        .expect("text");
    Value::from(text)
}

/// Reads the string out of an IBusText variant.
pub fn text_of(value: &Value<'_>) -> Option<String> {
    match value {
        Value::Value(inner) => text_of(inner),
        Value::Structure(s) => match s.fields().get(2)? {
            Value::Str(t) => Some(t.to_string()),
            _ => None,
        },
        _ => None,
    }
}

/// Text before `cursor` (counted in characters).
fn before_cursor(text: &str, cursor: u32) -> String {
    text.chars().take(cursor as usize).collect()
}

struct Factory {
    shared: SharedRef,
    next_id: AtomicU32,
}

#[interface(name = "org.freedesktop.IBus.Factory")]
impl Factory {
    async fn create_engine(
        &self,
        name: String,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        if name != ENGINE_NAME {
            return Err(zbus::fdo::Error::InvalidArgs(format!(
                "unknown engine {name}"
            )));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let path = OwnedObjectPath::try_from(format!("/org/freedesktop/IBus/Engine/Cowriter/{id}"))
            .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?;
        let iface = IbusEngine {
            shared: self.shared.clone(),
            path: path.clone(),
        };
        server
            .at(&path, iface)
            .await
            .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?;
        server
            .at(&path, Service)
            .await
            .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?;
        log::info!("IBus created engine at {}", path.as_str());
        Ok(path)
    }
}

/// IBus calls Destroy on every engine object it is done with.
struct Service;

#[interface(name = "org.freedesktop.IBus.Service")]
impl Service {
    fn destroy(&self) {}
}

struct IbusEngine {
    shared: SharedRef,
    path: OwnedObjectPath,
}

impl IbusEngine {
    fn with<R>(&self, f: impl FnOnce(&mut Shared) -> R) -> R {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard)
    }

    /// Handles one key event; true if Cowriter used it.
    fn key(s: &mut Shared, keyval: u32, state: u32) -> bool {
        {
            let Some(key) = classify(keyval, state) else {
                // Consume the release of a Tab we consumed.
                if s.swallowed_release == Some(keyval) {
                    s.swallowed_release = None;
                    return true;
                }
                return false;
            };
            let Some(engine) = s.engine.as_mut() else {
                return false;
            };
            let typed = match &key {
                Key::Text(t) => Some(t.clone()),
                _ => None,
            };
            match engine.on_key(key, &mut s.platform) {
                KeyAction::PassThrough => {
                    // The app will insert it; SetSurroundingText corrects us if not.
                    if let (Some(t), Some(before)) = (typed, &mut s.platform.text_before) {
                        before.push_str(&t);
                    }
                    false
                }
                KeyAction::Replace(text) => {
                    if let Some(text) = text {
                        s.platform.type_text(&text);
                    }
                    s.swallowed_release = Some(keyval);
                    true
                }
            }
        }
    }

    fn other_key(shared: &mut Shared) {
        if let Some(engine) = shared.engine.as_mut() {
            engine.on_key(Key::Other, &mut shared.platform);
        }
    }
}

#[interface(name = "org.freedesktop.IBus.Engine")]
impl IbusEngine {
    /// Every key goes through here. What the engine wants shown or typed is sent
    /// before the answer, so the app sees it in order.
    async fn process_key_event(
        &self,
        keyval: u32,
        _keycode: u32,
        state: u32,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> bool {
        let (handled, out) = self.with(|s| {
            let handled = Self::key(s, keyval, state);
            (handled, std::mem::take(&mut s.platform.out))
        });
        for o in out {
            emit_async(&emitter, o).await;
        }
        handled
    }

    fn focus_in(&self) {
        self.focus_in_id(String::new(), String::new());
    }

    fn focus_in_id(&self, _object_path: String, _client: String) {
        let path = self.path.clone();
        self.with(|s| {
            s.active_path = Some(path);
            s.platform.focused = true;
            s.platform.text_before = None;
            s.platform.out.push(Out::RequireSurroundingText);
        });
    }

    fn focus_out(&self) {
        self.focus_out_id(String::new());
    }

    fn focus_out_id(&self, _object_path: String) {
        self.with(|s| {
            Self::other_key(s);
            s.platform.focused = false;
            s.platform.text_before = None;
        });
    }

    fn reset(&self) {
        self.with(Self::other_key);
    }

    fn enable(&self) {
        self.with(|s| s.platform.out.push(Out::RequireSurroundingText));
    }

    fn disable(&self) {
        self.focus_out_id(String::new());
    }

    fn set_surrounding_text(&self, text: Value<'_>, cursor_pos: u32, anchor_pos: u32) {
        let Some(text) = text_of(&text) else { return };
        self.with(|s| {
            s.platform.text_before = Some(before_cursor(&text, cursor_pos));
            s.platform.has_selection = cursor_pos != anchor_pos;
            s.platform.mid_line = text
                .chars()
                .nth(cursor_pos as usize)
                .is_some_and(|c| c != '\n' && c != '\r');
        });
    }

    fn set_content_type(&self, purpose: u32, hints: u32) {
        self.with(|s| {
            s.platform.purpose = purpose;
            s.platform.hints = hints;
        });
    }

    #[zbus(property, name = "ContentType")]
    fn content_type_prop(&self) -> (u32, u32) {
        self.with(|s| (s.platform.purpose, s.platform.hints))
    }

    #[zbus(property, name = "ContentType")]
    fn set_content_type_prop(&self, value: (u32, u32)) {
        self.set_content_type(value.0, value.1);
    }

    fn set_capabilities(&self, _caps: u32) {}
    fn set_cursor_location(&self, _x: i32, _y: i32, _w: i32, _h: i32) {}
    fn set_cursor_location_relative(&self, _x: i32, _y: i32, _w: i32, _h: i32) {}
    fn property_activate(&self, _name: String, _state: u32) {}
    fn property_show(&self, _name: String) {}
    fn property_hide(&self, _name: String) {}
    fn candidate_clicked(&self, _index: u32, _button: u32, _state: u32) {}
    fn page_up(&self) {}
    fn page_down(&self) {}
    fn cursor_up(&self) {}
    fn cursor_down(&self) {}
}

/// Sends what the engine queued to the app as IBus engine signals.
fn emit(conn: &zbus::blocking::Connection, path: &ObjectPath<'_>, out: Out) {
    let result = match &out {
        Out::Preedit(text) => conn.emit_signal(
            None::<&str>,
            path,
            ENGINE_IFACE,
            "UpdatePreeditText",
            &(ibus_text(text, true), 0u32, true, PREEDIT_MODE_CLEAR),
        ),
        Out::HidePreedit => conn.emit_signal(
            None::<&str>,
            path,
            ENGINE_IFACE,
            "UpdatePreeditText",
            &(ibus_text("", false), 0u32, false, PREEDIT_MODE_CLEAR),
        ),
        Out::Commit(text) => conn.emit_signal(
            None::<&str>,
            path,
            ENGINE_IFACE,
            "CommitText",
            &(ibus_text(text, false),),
        ),
        Out::RequireSurroundingText => conn.emit_signal(
            None::<&str>,
            path,
            ENGINE_IFACE,
            "RequireSurroundingText",
            &(),
        ),
    };
    if let Err(e) = result {
        log::warn!("IBus signal {out:?} failed: {e}");
    }
}

/// Like `emit`, from inside a D-Bus method.
async fn emit_async(emitter: &SignalEmitter<'_>, out: Out) {
    let result = match &out {
        Out::Preedit(text) => {
            emitter
                .emit(
                    ENGINE_IFACE,
                    "UpdatePreeditText",
                    &(ibus_text(text, true), 0u32, true, PREEDIT_MODE_CLEAR),
                )
                .await
        }
        Out::HidePreedit => {
            emitter
                .emit(
                    ENGINE_IFACE,
                    "UpdatePreeditText",
                    &(ibus_text("", false), 0u32, false, PREEDIT_MODE_CLEAR),
                )
                .await
        }
        Out::Commit(text) => {
            emitter
                .emit(ENGINE_IFACE, "CommitText", &(ibus_text(text, false),))
                .await
        }
        Out::RequireSurroundingText => {
            emitter
                .emit(ENGINE_IFACE, "RequireSurroundingText", &())
                .await
        }
    };
    if let Err(e) = result {
        log::warn!("IBus signal {out:?} failed: {e}");
    }
}

fn connect(shared: SharedRef) -> zbus::Result<zbus::blocking::Connection> {
    let factory = Factory {
        shared,
        next_id: AtomicU32::new(1),
    };
    let builder = match std::env::var("IBUS_ADDRESS") {
        Ok(addr) if !addr.is_empty() => {
            zbus::blocking::connection::Builder::address(addr.as_str())?
        }
        _ => zbus::blocking::connection::Builder::ibus()?,
    };
    builder
        .name(BUS_NAME)?
        .serve_at("/org/freedesktop/IBus/Factory", factory)?
        .build()
}

/// Runs Cowriter as an IBus engine. Started by ibus-daemon with `--ibus`.
pub fn run(config: cowriter_core::Config) -> ! {
    let shared: SharedRef = Arc::new(Mutex::new(Shared {
        engine: None,
        platform: IbusPlatform::default(),
        active_path: None,
        swallowed_release: None,
    }));

    // Answer IBus right away; the model loads in the background.
    let conn = match connect(shared.clone()) {
        Ok(c) => c,
        Err(e) => crate::fatal("Cowriter could not connect to IBus.", &e.to_string()),
    };
    log::info!("connected to IBus as {BUS_NAME}");

    {
        let shared = shared.clone();
        std::thread::spawn(move || match Engine::new(config) {
            Ok(engine) => {
                shared.lock().unwrap_or_else(|e| e.into_inner()).engine = Some(engine);
                log::info!("Cowriter is ready");
            }
            Err(e) => log::error!("Cowriter could not start its model: {e}"),
        });
    }

    // Tick the engine and send its output, about every 30 ms.
    let (tx, rx) = mpsc::channel::<(OwnedObjectPath, Out)>();
    let ticker = {
        let shared = shared.clone();
        let tx: Sender<_> = tx;
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(30));
            let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
            let s = &mut *s;
            if let Some(engine) = s.engine.as_mut() {
                engine.tick(&mut s.platform);
            }
            let out = std::mem::take(&mut s.platform.out);
            if let Some(path) = &s.active_path {
                for o in out {
                    if tx.send((path.clone(), o)).is_err() {
                        return;
                    }
                }
            }
        })
    };
    let _ = ticker;
    for (path, out) in rx {
        emit(&conn, &path, out);
    }
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(classify(KEY_TAB, 0), Some(Key::Tab));
        assert_eq!(classify(KEY_TAB, SHIFT_MASK), Some(Key::ShiftTab));
        assert_eq!(classify(KEY_ISO_LEFT_TAB, SHIFT_MASK), Some(Key::ShiftTab));
        assert_eq!(classify(KEY_TAB, CONTROL_MASK), Some(Key::Other));
        assert_eq!(classify(KEY_TAB, RELEASE_MASK), None);
        assert_eq!(classify('a' as u32, 0), Some(Key::Text("a".into())));
        assert_eq!(
            classify('A' as u32, SHIFT_MASK),
            Some(Key::Text("A".into()))
        );
        assert_eq!(classify('c' as u32, CONTROL_MASK), Some(Key::Other));
        assert_eq!(classify(0xe9, 0), Some(Key::Text("é".into())));
        assert_eq!(classify(0x0100_20ac, 0), Some(Key::Text("€".into())));
        assert_eq!(classify(0xff0d, 0), Some(Key::Other)); // Return
        assert_eq!(classify(KEY_ESCAPE, 0), Some(Key::Escape));
    }

    #[test]
    fn ibus_text_round_trips() {
        let v = ibus_text("your help", true);
        assert_eq!(text_of(&v).as_deref(), Some("your help"));
        assert_eq!(v.value_signature().to_string(), "(sa{sv}sv)");
        assert_eq!(before_cursor("héllo world", 5), "héllo");
    }

    #[test]
    fn platform_reports_secure_fields() {
        let mut p = IbusPlatform {
            focused: true,
            text_before: Some("abc".into()),
            ..Default::default()
        };
        assert!(!p.focused_field().unwrap().secure);
        p.purpose = PURPOSE_PASSWORD;
        assert!(p.focused_field().unwrap().secure);
        p.purpose = PURPOSE_TERMINAL;
        assert_eq!(p.focused_field().unwrap().app_id, "terminal");
        p.focused = false;
        assert!(p.focused_field().is_none());
    }
}
