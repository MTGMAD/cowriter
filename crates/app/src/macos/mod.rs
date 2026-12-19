//! macOS layer: reads the focused text field through the Accessibility API,
//! watches keys with a Quartz event tap, and draws the suggestion in a
//! click-through panel at the caret.

#![allow(non_upper_case_globals)]

mod ffi;
mod overlay;
mod platform;

use crate::engine::{Engine, Key, KeyAction, Platform};
use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;
use core_foundation_sys::date::CFAbsoluteTimeGetCurrent;
use core_foundation_sys::mach_port::{CFMachPortCreateRunLoopSource, CFMachPortRef};
use core_foundation_sys::runloop::{
    kCFRunLoopCommonModes, CFRunLoopAddSource, CFRunLoopAddTimer, CFRunLoopGetMain,
    CFRunLoopTimerCreate, CFRunLoopTimerRef,
};
use ffi::*;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use platform::MacPlatform;
use std::cell::RefCell;
use std::ffi::c_void;

/// Marks events Cowriter posts itself, so the tap lets them through untouched.
const OWN_EVENT_MARK: i64 = 0x636F_7772; // "cowr"

struct State {
    engine: Engine,
    platform: MacPlatform,
    tap: CFMachPortRef,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Checks the permissions Cowriter needs, before the model is loaded, and exits
/// with instructions if one is missing.
pub fn check_permissions() {
    if !accessibility_trusted(true) {
        eprintln!(
            "\nCowriter needs permission to read the text you type.\n\
             macOS 27.3 and later: System Settings > Privacy & Security > System & App Protection Override,\n\
             click +, and add the app you ran Cowriter from (for example Terminal).\n\
             Older macOS: System Settings > Privacy & Security > Accessibility, and turn that app on.\n\
             Then quit that app (Cmd+Q) and start Cowriter again.\n"
        );
        std::process::exit(1);
    }
    // Creating a tap is the only reliable test for Input Monitoring.
    let tap = unsafe {
        CGEventTapCreate(
            kCGSessionEventTap,
            kCGHeadInsertEventTap,
            kCGEventTapOptionDefault,
            1 << kCGEventKeyDown,
            tap_callback,
            std::ptr::null_mut(),
        )
    };
    if tap.is_null() {
        unsafe { CGRequestListenEventAccess() };
        eprintln!(
            "\nCowriter needs Input Monitoring access to see when you press Tab.\n\
             Open System Settings > Privacy & Security > Input Monitoring, turn on the app you ran\n\
             Cowriter from (for example Terminal), then quit that app (Cmd+Q) and start Cowriter again.\n"
        );
        std::process::exit(1);
    }
    unsafe {
        core_foundation_sys::mach_port::CFMachPortInvalidate(tap);
        core_foundation_sys::base::CFRelease(tap as *const c_void);
    }
}

pub fn run(engine: Engine) {
    let mtm = MainThreadMarker::new().expect("Cowriter must start on the main thread");

    let app = NSApplication::sharedApplication(mtm);
    // No Dock icon and no menu bar takeover.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let mask: u64 = (1 << kCGEventKeyDown)
        | (1 << kCGEventLeftMouseDown)
        | (1 << kCGEventRightMouseDown)
        | (1 << kCGEventOtherMouseDown);
    let tap = unsafe {
        CGEventTapCreate(
            kCGSessionEventTap,
            kCGHeadInsertEventTap,
            kCGEventTapOptionDefault,
            mask,
            tap_callback,
            std::ptr::null_mut(),
        )
    };
    if tap.is_null() {
        unsafe { CGRequestListenEventAccess() };
        eprintln!(
            "\nCowriter could not watch the keyboard. Open System Settings > Privacy & Security >\n\
             Input Monitoring (and Accessibility), turn on the app you ran Cowriter from, then start it again.\n"
        );
        std::process::exit(1);
    }

    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            engine,
            platform: MacPlatform::new(mtm),
            tap,
        });
    });

    unsafe {
        let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
        CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
        CGEventTapEnable(tap, true);

        let timer = CFRunLoopTimerCreate(
            std::ptr::null(),
            CFAbsoluteTimeGetCurrent() + 0.03,
            0.03,
            0,
            0,
            timer_callback,
            std::ptr::null_mut(),
        );
        CFRunLoopAddTimer(CFRunLoopGetMain(), timer, kCFRunLoopCommonModes);
    }

    log::info!("Cowriter is running. Type in any app; press Tab to accept a word, Shift+Tab for all, Esc to dismiss. Ctrl+C here to quit.");
    app.run();
}

fn accessibility_trusted(prompt: bool) -> bool {
    let key = unsafe { CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt) };
    let options = CFDictionary::from_CFType_pairs(&[(key, CFBoolean::from(prompt))]);
    unsafe { AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) }
}

extern "C" fn timer_callback(_timer: CFRunLoopTimerRef, _info: *mut c_void) {
    STATE.with(|s| {
        if let Ok(mut guard) = s.try_borrow_mut() {
            if let Some(state) = guard.as_mut() {
                state.engine.tick(&mut state.platform);
            }
        }
    });
}

extern "C" fn tap_callback(
    _proxy: CGEventTapProxy,
    event_type: u32,
    event: CGEventRef,
    _info: *mut c_void,
) -> CGEventRef {
    if event_type == kCGEventTapDisabledByTimeout || event_type == kCGEventTapDisabledByUserInput {
        // macOS turns a slow tap off; turn it back on.
        STATE.with(|s| {
            if let Ok(guard) = s.try_borrow() {
                if let Some(state) = guard.as_ref() {
                    unsafe { CGEventTapEnable(state.tap, true) };
                }
            }
        });
        return event;
    }
    if unsafe { CGEventGetIntegerValueField(event, kCGEventSourceUserData) } == OWN_EVENT_MARK {
        return event;
    }
    let key = classify(event_type, event);
    let action = STATE.with(|s| {
        let Ok(mut guard) = s.try_borrow_mut() else {
            return KeyAction::PassThrough;
        };
        let Some(state) = guard.as_mut() else {
            return KeyAction::PassThrough;
        };
        let action = state.engine.on_key(key, &mut state.platform);
        if let KeyAction::Replace(Some(text)) = &action {
            state.platform.type_text(text);
        }
        action
    });
    match action {
        KeyAction::PassThrough => event,
        KeyAction::Replace(_) => std::ptr::null_mut(),
    }
}

fn classify(event_type: u32, event: CGEventRef) -> Key {
    if event_type != kCGEventKeyDown {
        return Key::Other;
    }
    let keycode = unsafe { CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode) };
    let flags = unsafe { CGEventGetFlags(event) };
    let shortcut = flags & (kCGEventFlagMaskCommand | kCGEventFlagMaskControl) != 0;
    match keycode {
        kVK_Tab if !shortcut && flags & kCGEventFlagMaskAlternate == 0 => {
            if flags & kCGEventFlagMaskShift != 0 {
                Key::ShiftTab
            } else {
                Key::Tab
            }
        }
        kVK_Escape => Key::Escape,
        _ if shortcut => Key::Other,
        _ => {
            let mut buf = [0u16; 8];
            let mut len = 0usize;
            unsafe {
                CGEventKeyboardGetUnicodeString(event, buf.len(), &mut len, buf.as_mut_ptr())
            };
            let text = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
            // Control characters (Return, Backspace) and function keys (arrows: U+F700..U+F8FF).
            let printable = !text.is_empty()
                && text
                    .chars()
                    .all(|c| !c.is_control() && !('\u{F700}'..='\u{F8FF}').contains(&c));
            if printable {
                Key::Text(text)
            } else {
                Key::Other
            }
        }
    }
}

/// Types `text` into the focused app, marking the events as our own.
pub(crate) fn post_text(text: &str) {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    // Apps reliably take about 20 UTF-16 units per event.
    for chunk in utf16.chunks(20) {
        for down in [true, false] {
            unsafe {
                let ev = CGEventCreateKeyboardEvent(std::ptr::null(), 0, down);
                if ev.is_null() {
                    continue;
                }
                CGEventSetFlags(ev, 0); // Shift may still be held from Shift+Tab.
                CGEventKeyboardSetUnicodeString(ev, chunk.len(), chunk.as_ptr());
                CGEventSetIntegerValueField(ev, kCGEventSourceUserData, OWN_EVENT_MARK);
                CGEventPost(kCGHIDEventTap, ev);
                core_foundation_sys::base::CFRelease(ev as *const c_void);
            }
        }
    }
}
