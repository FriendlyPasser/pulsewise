//! The Objective-C classes AppKit and WebKit call back into.

use std::cell::Cell;
use std::sync::Arc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplicationDelegate, NSEvent, NSEventModifierFlags, NSEventType, NSMenuItem, NSPanel, NSResponder, NSWindow,
    NSWindowDelegate,
};
use objc2_foundation::{NSNotification, NSRect};
use objc2_web_kit::{WKNavigation, WKNavigationDelegate, WKURLSchemeHandler, WKURLSchemeTask, WKWebView};

use crate::stats::DiskScanner;

const ESCAPE: u16 = 53;

define_class!(
    /// The dropdown under the menu bar icon. Escape hides it, like a menu.
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PulsewisePanel"]
    pub struct PulsePanel;

    impl PulsePanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            false
        }

        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            // Checked before the web view sees the key, so the page cannot keep it.
            if event.r#type() == NSEventType::KeyDown && event.keyCode() == ESCAPE {
                let mods = event.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
                let chords = NSEventModifierFlags::Shift
                    | NSEventModifierFlags::Control
                    | NSEventModifierFlags::Option
                    | NSEventModifierFlags::Command;
                if (mods & chords).is_empty() {
                    self.orderOut(None);
                    return;
                }
            }
            unsafe { msg_send![super(self), sendEvent: event] }
        }
    }
);

impl PulsePanel {
    pub fn new(mtm: MainThreadMarker, rect: NSRect, style: objc2_app_kit::NSWindowStyleMask) -> Retained<PulsePanel> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe {
            msg_send![super(this), initWithContentRect: rect, styleMask: style, backing: objc2_app_kit::NSBackingStoreType::Buffered, defer: false]
        }
    }
}

define_class!(
    /// Receives the status item's clicks and the menus' choices.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PulsewiseTarget"]
    pub struct Target;

    impl Target {
        #[unsafe(method(statusItemClicked:))]
        fn status_item_clicked(&self, _sender: Option<&AnyObject>) {
            super::status_item_clicked(self.mtm());
        }

        #[unsafe(method(metricClicked:))]
        fn metric_clicked(&self, sender: &NSMenuItem) {
            super::metric_clicked(sender.tag());
        }

        #[unsafe(method(restoreDefaults:))]
        fn restore_defaults(&self, _sender: Option<&AnyObject>) {
            super::restore_defaults();
        }

        #[unsafe(method(loginClicked:))]
        fn login_clicked(&self, _sender: Option<&AnyObject>) {
            super::login_clicked();
        }

        #[unsafe(method(checkForUpdates:))]
        fn check_for_updates(&self, _sender: Option<&AnyObject>) {
            super::check_for_updates();
        }

        #[unsafe(method(quitPulsewise:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            super::quit(self.mtm());
        }
    }

    unsafe impl NSObjectProtocol for Target {}
);

impl Target {
    pub fn new(mtm: MainThreadMarker) -> Retained<Target> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

pub struct WebIvars {
    /// None for the panel; the scanner to stop for the detail window.
    pub detail: Option<Arc<DiskScanner>>,
    pub closed: Cell<bool>,
}

define_class!(
    /// Window and navigation events for the panel or the detail window.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PulsewiseWebDelegate"]
    #[ivars = WebIvars]
    pub struct WebDelegate;

    unsafe impl NSObjectProtocol for WebDelegate {}

    unsafe impl NSWindowDelegate for WebDelegate {
        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, notification: &NSNotification) {
            // The panel hides when it loses focus, like a menu.
            if self.ivars().detail.is_none() {
                if let Some(window) = notification_window(notification) {
                    window.orderOut(None);
                }
            }
        }

        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, notification: &NSNotification) {
            if let Some(scanner) = &self.ivars().detail {
                if !self.ivars().closed.replace(true) {
                    scanner.cancel();
                    if let Some(window) = notification_window(notification) {
                        super::detail_closed(&window);
                    }
                }
            }
        }
    }

    unsafe impl WKNavigationDelegate for WebDelegate {
        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish_navigation(&self, web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
            if self.ivars().detail.is_none() {
                super::send_reduced_motion(web_view);
            } else if let Some(window) = web_view.window() {
                super::show_detail(&window);
            }
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn content_process_did_terminate(&self, web_view: &WKWebView) {
            // WebKit's renderer can be killed, after sleep for one; a blank
            // page would stay otherwise.
            unsafe { web_view.reload() };
        }
    }
);

fn notification_window(notification: &NSNotification) -> Option<Retained<NSWindow>> {
    notification.object()?.downcast::<NSWindow>().ok()
}

impl WebDelegate {
    pub fn new(mtm: MainThreadMarker, detail: Option<Arc<DiskScanner>>) -> Retained<WebDelegate> {
        let this = Self::alloc(mtm).set_ivars(WebIvars { detail, closed: Cell::new(false) });
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    /// Serves pulsewise:// from the panel's HTTP handler.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PulsewiseSchemeHandler"]
    pub struct SchemeHandler;

    unsafe impl NSObjectProtocol for SchemeHandler {}

    unsafe impl WKURLSchemeHandler for SchemeHandler {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start(&self, _web_view: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            super::scheme::start(task);
        }

        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop(&self, _web_view: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            super::scheme::stop(task);
        }
    }
);

impl SchemeHandler {
    pub fn new(mtm: MainThreadMarker) -> Retained<SchemeHandler> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    /// Shuts the samplers and updater down on the way out.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PulsewiseAppDelegate"]
    pub struct AppDelegate;

    unsafe impl NSObjectProtocol for AppDelegate {}

    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _notification: &NSNotification) {
            super::shutdown();
        }
    }
);

impl AppDelegate {
    pub fn new(mtm: MainThreadMarker) -> Retained<AppDelegate> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}
