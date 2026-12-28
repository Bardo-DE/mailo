//! `NSApplicationDelegate` for what AppKit sends it that winit does not: the Dock icon clicked
//! while mailo runs, and whether mailo may quit now. The `unsafe` is `define_class!`, which objc2
//! cannot expand without, and the untyped message to the quit's Apple event.
// The crate denies `unsafe_code`; objc2 cannot expand its class and URL macros without it.
#![allow(
    unsafe_code,
    reason = "objc2 cannot expand its macros or call its framework bindings without it"
)]

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSApplicationDelegate, NSApplicationTerminateReply};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSObject, NSObjectProtocol};
use std::cell::RefCell;

type Handler = Box<dyn Fn()>;
type QuitHandler = Box<dyn Fn() -> bool>;

/// `keyAEQuitReason`, `'why?'`: on the quit event a log out, restart or shut down sends.
const QUIT_REASON: u32 = u32::from_be_bytes(*b"why?");

/// Whether the quit being asked for is the session ending, which is never held back.
fn session_is_ending() -> bool {
    let Some(event) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else {
        return false;
    };
    let why: Option<Retained<NSAppleEventDescriptor>> =
        unsafe { msg_send![&*event, attributeDescriptorForKeyword: QUIT_REASON] };
    why.is_some()
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MailoApplicationDelegate"]
    #[ivars = Handler]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn application_should_handle_reopen(
            &self,
            application: &NSApplication,
            has_visible_windows: bool,
        ) -> bool {
            // Answering `false` skips AppKit's own handling, which is what brings a minimized
            // window back, and the callback's raise cannot: winit leaves a minimized window be.
            if !has_visible_windows {
                for window in application.windows().to_vec() {
                    if window.isMiniaturized() {
                        window.deminiaturize(None);
                    }
                }
            }
            (self.ivars())();
            // The event is ours: the callback raises the window or opens one.
            false
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn application_should_terminate(
            &self,
            _application: &NSApplication,
        ) -> NSApplicationTerminateReply {
            let held = !session_is_ending()
                && QUIT.with(|hear| hear.borrow().as_ref().is_some_and(|hear| hear()));
            if held {
                NSApplicationTerminateReply::TerminateCancel
            } else {
                NSApplicationTerminateReply::TerminateNow
            }
        }
    }
);

thread_local! {
    /// `NSApplication` keeps its delegate weakly; the main thread keeps it alive here.
    static DELEGATE: RefCell<Option<Retained<Delegate>>> = const { RefCell::new(None) };
    /// Who is told that mailo was asked to quit.
    static QUIT: RefCell<Option<QuitHandler>> = const { RefCell::new(None) };
}

/// Make `on_quit` hear each Quit (the menu, ⌘Q, the Dock's), on the main thread: while it answers
/// `true`, mailo does not end there, and ending it is the callback's to do. A log out, restart or
/// shut down is not asked about. False, changing nothing, where [`hear_reopen`] has set no
/// delegate for it to go by.
pub fn hear_quit(on_quit: impl Fn() -> bool + 'static) -> bool {
    if DELEGATE.with(|slot| slot.borrow().is_none()) {
        return false;
    }
    QUIT.with(|slot| *slot.borrow_mut() = Some(Box::new(on_quit)));
    true
}

/// Make `on_reopen` hear the Dock icon clicked, or the application opened again, while it runs.
/// False, changing nothing, off the main thread or when another delegate is set already. Call it
/// once the event loop exists: winit creates `NSApplication` itself, and asking for the shared one
/// earlier is not supported.
pub fn hear_reopen(on_reopen: impl Fn() + 'static) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    if app.delegate().is_some() {
        return false;
    }
    let this = Delegate::alloc(mtm).set_ivars(Box::new(on_reopen));
    let delegate: Retained<Delegate> = unsafe { msg_send![super(this), init] };
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    DELEGATE.with(|slot| *slot.borrow_mut() = Some(delegate));
    true
}
