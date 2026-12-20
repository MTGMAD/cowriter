//! The ghost-text panel: borderless, transparent, click-through, never focused.

use crate::engine::{FontHint, Rect};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSFont, NSPanel, NSScreen, NSStatusWindowLevel, NSTextField,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

pub struct Overlay {
    mtm: MainThreadMarker,
    panel: Retained<NSPanel>,
    label: Retained<NSTextField>,
    visible: bool,
}

impl Overlay {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(10.0, 10.0));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setIgnoresMouseEvents(true);
        panel.setLevel(NSStatusWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );

        let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        label.setTextColor(Some(&NSColor::systemGrayColor()));
        label.setDrawsBackground(false);
        label.setBezeled(false);
        label.setEditable(false);
        label.setSelectable(false);
        panel.setContentView(Some(&label));

        Self {
            mtm,
            panel,
            label,
            visible: false,
        }
    }

    /// Shows `text` starting at the caret. `caret` is in top-left-origin screen points.
    pub fn show(&mut self, text: &str, caret: Rect, font: Option<&FontHint>) {
        // Match the field's own font where the app reports it.
        let size = font
            .map(|f| f.size)
            .unwrap_or(caret.h * 0.78)
            .clamp(8.0, 72.0);
        let ns_font = font
            .and_then(|f| f.name.as_deref())
            .and_then(|name| NSFont::fontWithName_size(&NSString::from_str(name), size))
            .unwrap_or_else(|| NSFont::systemFontOfSize(size));
        self.label.setFont(Some(&ns_font));
        // Keep it on one line and inside the field: drop words from the end
        // until it fits in the room the field has left (caret.w, 0 if unknown).
        let room = if caret.w > 0.0 {
            caret.w - 6.0
        } else {
            f64::MAX
        };
        let mut shown = text.to_string();
        let size = loop {
            self.label.setStringValue(&NSString::from_str(&shown));
            self.label.sizeToFit();
            let size = self.label.frame().size;
            if size.width <= room {
                break size;
            }
            match shown.trim_end().rfind(' ') {
                Some(i) if i > 0 => shown.truncate(i),
                _ => {
                    self.hide();
                    return;
                }
            }
        };

        // Accessibility uses a top-left origin on the primary screen; AppKit uses bottom-left.
        let screens = NSScreen::screens(self.mtm);
        let primary_height = screens
            .firstObject()
            .map(|s| s.frame().size.height)
            .unwrap_or(0.0);
        let caret_bottom = primary_height - (caret.y + caret.h);
        // Sit on the same baseline as the text: align the label's bottom with the
        // bottom of the caret's line, less the font's descent difference.
        let descent = -ns_font.descender();
        let line_descent = (caret.h - ns_font.ascender() - descent).max(0.0) / 2.0 + descent;
        let y = caret_bottom + line_descent - descent - label_inset(&size, &ns_font);
        // Labels pad their text by about 2 points on the left.
        let frame = NSRect::new(NSPoint::new(caret.x - 2.0, y), size);
        self.panel.setFrame_display(frame, true);
        if !self.visible {
            self.panel.orderFrontRegardless();
            self.visible = true;
        }
    }

    pub fn hide(&mut self) {
        if self.visible {
            self.panel.orderOut(None);
            self.visible = false;
        }
    }
}

/// Extra space a label's cell puts below the font's descender.
fn label_inset(size: &NSSize, font: &NSFont) -> f64 {
    ((size.height - (font.ascender() - font.descender())) / 2.0).max(0.0)
}
