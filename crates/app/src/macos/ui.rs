//! Menu-bar icon and dialogs, for when Cowriter runs as an app with no Terminal.

use objc2::rc::Retained;
use objc2::{sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSApplication, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::NSString;
use std::io::IsTerminal;

/// Adds the Cowriter icon to the menu bar, with a Quit item. Keep the returned
/// item alive for as long as the icon should show.
pub fn status_item(mtm: MainThreadMarker) -> Retained<NSStatusItem> {
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = item.button(mtm) {
        let symbol = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str("text.cursor"),
            Some(&NSString::from_str("Cowriter")),
        );
        match symbol {
            Some(image) => {
                image.setTemplate(true);
                button.setImage(Some(&image));
            }
            None => button.setTitle(&NSString::from_str("Cw")),
        }
        button.setToolTip(Some(&NSString::from_str(
            "Cowriter: Tab accepts a word, Shift+Tab all, Esc hides",
        )));
    }

    let menu = NSMenu::new(mtm);
    let info = NSMenuItem::new(mtm);
    info.setTitle(&NSString::from_str("Cowriter is on"));
    info.setEnabled(false);
    menu.addItem(&info);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    // terminate: goes up the responder chain to NSApplication.
    let quit = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str("Quit Cowriter"),
            Some(sel!(terminate:)),
            &NSString::from_str("q"),
        )
    };
    menu.addItem(&quit);
    item.setMenu(Some(&menu));
    item
}

/// Shows `message` and exits. In a terminal it is printed; as an app it is a dialog.
pub fn fail(title: &str, message: &str) -> ! {
    if std::io::stderr().is_terminal() {
        eprintln!("\n{title}\n{message}\n");
    } else if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(title));
        alert.setInformativeText(&NSString::from_str(message));
        alert.addButtonWithTitle(&NSString::from_str("Quit"));
        alert.runModal();
    }
    log::error!("{title} {message}");
    std::process::exit(1);
}
