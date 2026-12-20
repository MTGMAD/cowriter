//! Reads the focused text field through the Accessibility API.

use super::ffi::*;
use super::overlay::Overlay;
use crate::engine::{Field, FontHint, Platform, Rect};
use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::string::CFString;
use core_foundation_sys::base::CFRange;
use objc2::MainThreadMarker;
use objc2_app_kit::NSWorkspace;

/// Characters before the caret to read.
const READ_CHARS: isize = 2000;

pub struct MacPlatform {
    system: Cf,
    overlay: Overlay,
    /// Last app we asked to expose its accessibility tree (Chromium/Electron apps).
    prepared_pid: i32,
    /// That app's accessibility element.
    app_el: Option<Cf>,
    /// Why the last read found no usable field, logged once per change.
    last_miss: String,
}

impl MacPlatform {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let system =
            Cf::new(unsafe { AXUIElementCreateSystemWide() }).expect("AXUIElementCreateSystemWide");
        // A hung app must not freeze typing everywhere.
        unsafe { AXUIElementSetMessagingTimeout(system.0, 0.15) };
        Self {
            system,
            overlay: Overlay::new(mtm),
            prepared_pid: 0,
            app_el: None,
            last_miss: String::new(),
        }
    }

    /// Chromium and Electron apps build their accessibility tree only when asked.
    fn prepare_app(&mut self, pid: i32) {
        if pid == self.prepared_pid {
            return;
        }
        self.prepared_pid = pid;
        self.app_el = Cf::new(unsafe { AXUIElementCreateApplication(pid) });
        if let Some(app) = &self.app_el {
            unsafe { AXUIElementSetMessagingTimeout(app.0, 0.15) };
            let yes = CFBoolean::true_value();
            for name in ["AXManualAccessibility", "AXEnhancedUserInterface"] {
                let name = CFString::new(name);
                unsafe {
                    AXUIElementSetAttributeValue(
                        app.0,
                        name.as_concrete_TypeRef(),
                        yes.as_CFTypeRef(),
                    )
                };
            }
        }
    }
}

impl MacPlatform {
    /// Logs, once, why this app's field can't be read, to help support new apps.
    fn miss(&mut self, app_id: &str, why: &str) -> Option<Field> {
        let key = format!("{app_id}: {why}");
        if key != self.last_miss {
            log::info!("no suggestions in {key}");
            self.last_miss = key;
        }
        None
    }

    /// The focused element: asked system-wide first, then of the app itself
    /// (some Electron apps only answer the second).
    fn focused_element(&self) -> Option<Cf> {
        attr(self.system.0, "AXFocusedUIElement")
            .or_else(|| attr(self.app_el.as_ref()?.0, "AXFocusedUIElement"))
    }
}

impl Platform for MacPlatform {
    fn focused_field(&mut self) -> Option<Field> {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let app_name = app.localizedName().map(|s| s.to_string());
        let app_id = app
            .bundleIdentifier()
            .map(|s| s.to_string())
            .or_else(|| app_name.clone())
            .unwrap_or_default();
        self.prepare_app(app.processIdentifier());

        let Some(el) = self.focused_element() else {
            return self.miss(&app_id, "no focused element");
        };
        let role = attr(el.0, "AXRole")
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        let subrole = attr(el.0, "AXSubrole")
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        let secure = role == "AXSecureTextField" || subrole == "AXSecureTextField";
        if secure {
            return Some(Field {
                app_id,
                app_name,
                text_before_caret: String::new(),
                caret: Rect::default(),
                secure: true,
                has_selection: false,
                mid_line: false,
                font: None,
            });
        }

        let Some(sel) = attr(el.0, "AXSelectedTextRange").and_then(|v| v.as_range()) else {
            return self.miss(&app_id, &format!("{role} has no text selection range"));
        };
        let loc = sel.location;
        let start = (loc - READ_CHARS).max(0);
        let text_before_caret = param_attr_range(
            el.0,
            "AXStringForRange",
            CFRange {
                location: start,
                length: loc - start,
            },
        )
        .and_then(|v| v.as_string())
        .or_else(|| {
            // Fallback: slice the whole value (indices are UTF-16 units).
            let value = attr(el.0, "AXValue")?.as_string()?;
            let utf16: Vec<u16> = value.encode_utf16().collect();
            let end = (loc as usize).min(utf16.len());
            Some(String::from_utf16_lossy(
                &utf16[(start as usize).min(end)..end],
            ))
        });
        let Some(text_before_caret) = text_before_caret else {
            return self.miss(&app_id, &format!("{role} gave no text"));
        };

        let Some(mut caret) = caret_rect(el.0, loc, &text_before_caret) else {
            return self.miss(&app_id, &format!("{role} gave no caret position"));
        };
        // caret.w carries the room left before the field's (or window's) right edge.
        if let Some(right) = right_edge(el.0) {
            caret.w = (right - caret.x).max(0.0);
        }
        let font = if loc > 0 {
            font_before(el.0, loc)
        } else {
            None
        };
        log::trace!("caret {caret:?} font {font:?}");
        self.last_miss.clear();
        Some(Field {
            app_id,
            app_name,
            text_before_caret,
            caret,
            secure: false,
            has_selection: sel.length > 0,
            mid_line: text_follows(el.0, loc),
            font,
        })
    }

    fn show(&mut self, text: &str, caret: Rect, font: Option<&FontHint>) {
        self.overlay.show(text, caret, font);
    }

    fn hide(&mut self) {
        self.overlay.hide();
    }

    fn type_text(&mut self, text: &str) {
        super::post_text(text);
    }
}

/// Screen rectangle of the caret, top-left origin.
///
/// The character just before the caret gives the most reliable line position:
/// many apps (Notes among them) report odd rectangles for an empty range.
fn caret_rect(el: AXUIElementRef, loc: isize, text_before: &str) -> Option<Rect> {
    let prev_is_newline = text_before.ends_with('\n') || text_before.ends_with('\r');
    if loc > 0 && !prev_is_newline {
        let prev_len = text_before
            .chars()
            .last()
            .map(|c| c.len_utf16() as isize)
            .unwrap_or(1);
        if let Some(r) = param_attr_range(
            el,
            "AXBoundsForRange",
            CFRange {
                location: loc - prev_len,
                length: prev_len,
            },
        )
        .and_then(|v| v.as_rect())
        {
            if r.size.height > 1.0 {
                return Some(Rect {
                    x: r.origin.x + r.size.width,
                    y: r.origin.y,
                    w: 0.0,
                    h: r.size.height,
                });
            }
        }
    }
    if let Some(r) = param_attr_range(
        el,
        "AXBoundsForRange",
        CFRange {
            location: loc,
            length: 0,
        },
    )
    .and_then(|v| v.as_rect())
    {
        if r.size.height > 1.0 {
            return Some(Rect {
                x: r.origin.x,
                y: r.origin.y,
                w: 0.0,
                h: r.size.height,
            });
        }
    }
    None
}

/// True when the character after the caret is on the same line.
fn text_follows(el: AXUIElementRef, loc: isize) -> bool {
    param_attr_range(
        el,
        "AXStringForRange",
        CFRange {
            location: loc,
            length: 1,
        },
    )
    .and_then(|v| v.as_string())
    .and_then(|t| t.chars().next())
    .is_some_and(|c| c != '\n' && c != '\r' && c != '\u{2028}')
}

/// Right edge, in screen points, of the text field, or of its window if the
/// field doesn't say. Suggestions must not run past it.
fn right_edge(el: AXUIElementRef) -> Option<f64> {
    let frame = |e: AXUIElementRef| {
        attr(e, "AXFrame")
            .and_then(|v| v.as_rect())
            .filter(|r| r.size.width > 20.0)
            .map(|r| r.origin.x + r.size.width)
    };
    let window = attr(el, "AXWindow").and_then(|w| frame(w.0));
    match (frame(el), window) {
        (Some(f), Some(w)) => Some(f.min(w)),
        (f, w) => f.or(w),
    }
}

/// The font of the character before the caret, read from the field's attributed text.
fn font_before(el: AXUIElementRef, loc: isize) -> Option<FontHint> {
    use core_foundation_sys::attributed_string::{
        CFAttributedStringGetAttribute, CFAttributedStringGetLength, CFAttributedStringGetTypeID,
    };
    use core_foundation_sys::base::CFGetTypeID;
    use core_foundation_sys::dictionary::{CFDictionaryGetTypeID, CFDictionaryGetValue};
    use core_foundation_sys::number::{kCFNumberFloat64Type, CFNumberGetTypeID, CFNumberGetValue};

    let attributed = param_attr_range(
        el,
        "AXAttributedStringForRange",
        CFRange {
            location: loc - 1,
            length: 1,
        },
    )?;
    unsafe {
        if CFGetTypeID(attributed.0) != CFAttributedStringGetTypeID()
            || CFAttributedStringGetLength(attributed.0 as _) < 1
        {
            return None;
        }
        let key = CFString::new("AXFont");
        let font = CFAttributedStringGetAttribute(
            attributed.0 as _,
            0,
            key.as_concrete_TypeRef(),
            std::ptr::null_mut(),
        );
        if font.is_null() || CFGetTypeID(font) != CFDictionaryGetTypeID() {
            return None;
        }
        let size_key = CFString::new("AXFontSize");
        let size = CFDictionaryGetValue(font as _, size_key.as_CFTypeRef());
        if size.is_null() || CFGetTypeID(size) != CFNumberGetTypeID() {
            return None;
        }
        let mut value = 0f64;
        if !CFNumberGetValue(
            size as _,
            kCFNumberFloat64Type,
            &mut value as *mut f64 as *mut _,
        ) || value < 4.0
        {
            return None;
        }
        let name_key = CFString::new("AXFontName");
        let name = CFDictionaryGetValue(font as _, name_key.as_CFTypeRef());
        let name = if name.is_null() {
            None
        } else {
            Cf::new(core_foundation_sys::base::CFRetain(name)).and_then(|n| n.as_string())
        };
        Some(FontHint { name, size: value })
    }
}
