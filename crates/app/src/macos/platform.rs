//! Reads the focused text field through the Accessibility API.

use super::ffi::*;
use super::overlay::Overlay;
use crate::engine::{Field, Platform, Rect};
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
        }
    }

    /// Chromium and Electron apps build their accessibility tree only when asked.
    fn prepare_app(&mut self, pid: i32) {
        if pid == self.prepared_pid {
            return;
        }
        self.prepared_pid = pid;
        if let Some(app) = Cf::new(unsafe { AXUIElementCreateApplication(pid) }) {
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

        let el = attr(self.system.0, "AXFocusedUIElement")?;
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
            });
        }

        let sel = attr(el.0, "AXSelectedTextRange")?.as_range()?;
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
        })?;

        let caret = caret_rect(el.0, loc)?;
        Some(Field {
            app_id,
            app_name,
            text_before_caret,
            caret,
            secure: false,
            has_selection: sel.length > 0,
        })
    }

    fn show(&mut self, text: &str, caret: Rect) {
        self.overlay.show(text, caret);
    }

    fn hide(&mut self) {
        self.overlay.hide();
    }

    fn type_text(&mut self, text: &str) {
        super::post_text(text);
    }
}

/// Screen rectangle of the caret, top-left origin.
fn caret_rect(el: AXUIElementRef, loc: isize) -> Option<Rect> {
    // A zero-length range gives the caret itself in most apps.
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
    // Otherwise use the right edge of the character before the caret.
    if loc > 0 {
        if let Some(r) = param_attr_range(
            el,
            "AXBoundsForRange",
            CFRange {
                location: loc - 1,
                length: 1,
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
    None
}
