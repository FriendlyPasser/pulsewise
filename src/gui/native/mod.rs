//! The AppKit host: the menu bar item and its menu, the dropdown panel, the
//! detail window, and the application lifecycle.
//!
//! Everything here runs on the main thread. Other threads reach it through
//! the main dispatch queue. The state is borrowed only for short, plain
//! updates: menus, alerts and animations run the event loop, and are always
//! started with the borrow released.

mod classes;
mod scheme;
mod system;

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{ProtocolObject, Sel};
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, Message, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertStyle, NSApplication, NSApplicationActivationPolicy, NSAutoresizingMaskOptions,
    NSCellImagePosition, NSColor, NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSEventMask,
    NSEventModifierFlags, NSEventType, NSFloatingWindowLevel, NSImage, NSImageNameCaution, NSImageNameInfo, NSMenu,
    NSMenuItem, NSOpenPanel, NSPopUpMenuWindowLevel, NSScreen, NSStatusBar, NSStatusItem,
    NSUserInterfaceItemIdentification, NSVariableStatusItemLength, NSView, NSVisualEffectBlendingMode,
    NSVisualEffectState, NSVisualEffectView, NSWindow, NSWindowCollectionBehavior, NSWindowOrderingMode,
    NSWindowStyleMask, NSWindowTabbingMode, NSWindowTitleVisibility, NSWorkspace,
    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
};
use objc2_foundation::{
    NSData, NSNotification, NSOperationQueue, NSPoint, NSProcessInfo, NSRect, NSSize, NSString, NSURL, NSURLRequest,
};
use objc2_web_kit::{WKWebView, WKWebViewConfiguration};

use super::loginitem::{self, CheckItem, LoginItemDriver, LoginPrompt};
use super::messages::{GuiMessages, messages_for_locale};
use super::preferences::{self, DEFAULT_TRAY_METRICS, TRAY_OPTIONS, TrayMetrics};
use super::trayicon::{TrayBars, TrayRenderer, tray_presentation};
use super::{DETAIL_WINDOW_NAME, MetricItem, PANEL_WIDTH};
use crate::ctx::Context;
use crate::log::logf;
use crate::panel::{self, DiskUi, Handler, Host, Locale};
use crate::stats::{DiskScanner, Sampler, Snapshot};
use crate::update::{self, Updater};
use classes::{AppDelegate, PulsePanel, SchemeHandler, Target, WebDelegate};

const PANEL_HEIGHT: f64 = 440.0;
const TRAY_WINDOW_OFFSET: f64 = 6.0;

struct Detail {
    window: Retained<NSWindow>,
    view: Retained<WKWebView>,
    _delegate: Retained<WebDelegate>,
}

struct Ui {
    loc: Locale,
    msg: &'static GuiMessages,
    ctx: Context,
    sampler: Arc<Sampler>,
    scanner: Arc<DiskScanner>,
    updater: Arc<Updater>,
    scheme: Retained<SchemeHandler>,
    target: Retained<Target>,
    panel: Retained<PulsePanel>,
    panel_view: Retained<WKWebView>,
    _panel_delegate: Retained<WebDelegate>,
    detail: Option<Detail>,
    status_item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    metric_items: Vec<MenuCheck>,
    login_item: Option<MenuCheck>,
    renderer: TrayRenderer,
    shown_bars: Option<TrayBars>,
    shown_tip: String,
    selected: TrayMetrics,
    prefs_path: String,
    shut_down: bool,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

/// Runs f on the state, unless it is not set up yet, gone, or borrowed.
fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|ui| match ui.try_borrow_mut() {
        Ok(mut ui) => ui.as_mut().map(f),
        Err(_) => {
            logf!("pulsewise: UI state is busy");
            None
        }
    })
}

fn main_async(f: impl FnOnce(MainThreadMarker) + Send + 'static) {
    dispatch2::DispatchQueue::main().exec_async(move || f(MainThreadMarker::new().expect("main thread")));
}

fn main_sync<R: Send>(f: impl FnOnce(MainThreadMarker) -> R + Send) -> R {
    dispatch2::run_on_main(f)
}

fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

/// A checkbox in a menu.
struct MenuCheck(Retained<NSMenuItem>);

impl MetricItem for MenuCheck {
    fn set_checked(&mut self, checked: bool) {
        self.0.setState(if checked { NSControlStateValueOn } else { NSControlStateValueOff });
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.0.setEnabled(enabled);
    }
}

impl CheckItem for MenuCheck {
    fn set_checked(&mut self, checked: bool) {
        MetricItem::set_checked(self, checked);
    }
    fn set_tooltip(&mut self, tooltip: &str) {
        self.0.setToolTip(Some(&ns(tooltip)));
    }
}

// ---- the host the panel's HTTP handler drives ----

struct NativeHost {
    msg: &'static GuiMessages,
}

impl Host for NativeHost {
    fn fit_panel(&self, height: i64) {
        main_sync(move |_| {
            let Some(panel) = with_ui(|ui| ui.panel.clone()) else { return };
            set_size(&panel, PANEL_WIDTH, height as f64);
        });
    }

    fn open_memory(&self) {
        main_async(|mtm| open_detail_window(mtm, "/memory.html"));
    }

    fn open_disk(&self) {
        main_async(|mtm| open_detail_window(mtm, "/disk.html"));
    }

    fn quit(&self) {
        main_async(quit);
    }

    fn disk_ui(&self) -> Option<&dyn DiskUi> {
        Some(self)
    }
}

impl DiskUi for NativeHost {
    fn choose_disk_directory(&self, initial: &str) -> Result<(String, bool), String> {
        let dir = super::resolve_existing_dir(initial);
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let title = self.msg.choose_folder_title;
        let button = self.msg.choose_folder_btn;
        main_async(move |mtm| {
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setMessage(Some(&ns(title)));
            panel.setTitle(Some(&ns(title)));
            if !dir.is_empty() {
                panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&ns(&dir))));
            }
            panel.setPrompt(Some(&ns(button)));
            panel.setCanChooseFiles(false);
            panel.setCanChooseDirectories(true);
            panel.setCanCreateDirectories(false);
            panel.setShowsHiddenFiles(false);
            panel.setAllowsMultipleSelection(false);
            panel.setResolvesAliases(false);
            panel.setExtensionHidden(false);
            panel.setTreatsFilePackagesAsDirectories(false);
            panel.setAllowsOtherFileTypes(false);
            let done_panel = panel.clone();
            let handler = RcBlock::new(move |result: isize| {
                let mut path = String::new();
                if result == objc2_app_kit::NSModalResponseOK {
                    if let Some(url) = done_panel.URLs().firstObject() {
                        if let Some(p) = url.path() {
                            path = p.to_string();
                        }
                    }
                }
                let _ = tx.send(path);
            });
            match with_ui(|ui| ui.detail.as_ref().map(|d| d.window.clone())).flatten() {
                Some(window) => panel.beginSheetModalForWindow_completionHandler(&window, &handler),
                None => panel.beginWithCompletionHandler(&handler),
            }
        });
        let path = rx.recv().unwrap_or_default();
        let cancelled = path.is_empty();
        Ok((path, cancelled))
    }

    fn reveal_in_finder(&self, path: &str) -> Result<(), String> {
        super::reveal_in_finder(path)
    }

    fn move_to_trash(&self, path: &str) -> Result<(), String> {
        super::check_path(path)?;
        system::move_to_trash(path)
    }
}

// ---- windows ----

/// Resizes like Wails did: the content first, then the frame, animated,
/// keeping the bottom-left corner.
fn set_size(window: &NSWindow, width: f64, height: f64) {
    let content = window.contentRectForFrameRect(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height)));
    window.setContentSize(content.size);
    let origin = window.frame().origin;
    window.setFrame_display_animate(NSRect::new(origin, NSSize::new(width, height)), true, true);
}

fn new_web_view(
    mtm: MainThreadMarker,
    scheme: &SchemeHandler,
    frame: NSRect,
    delegate: &WebDelegate,
    path: &str,
) -> Retained<WKWebView> {
    unsafe {
        let config = WKWebViewConfiguration::new(mtm);
        config.setSuppressesIncrementalRendering(true);
        config.setApplicationNameForUserAgent(Some(&ns("Pulsewise")));
        config.setURLSchemeHandler_forURLScheme(Some(ProtocolObject::from_ref(scheme)), &ns(scheme::SCHEME));
        let view = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &config);
        view.setNavigationDelegate(Some(ProtocolObject::from_ref(delegate)));
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        if let Some(url) = NSURL::URLWithString(&ns(&format!("{}{path}", scheme::ORIGIN))) {
            view.loadRequest(&NSURLRequest::requestWithURL(&url));
        }
        view
    }
}

/// The Wails window defaults: a clear, non-opaque window that drags by its
/// background, holding a plain view that holds the web view.
fn prepare_window(window: &NSWindow, content: &NSView) {
    window.setAlphaValue(1.0);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setOpaque(false);
    window.setMovableByWindowBackground(true);
    unsafe { window.setReleasedWhenClosed(false) };
    content.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    window.setContentView(Some(content));
    window.setTabbingMode(NSWindowTabbingMode::Disallowed);
}

/// The dropdown: frameless, translucent, rounded, above other windows, on
/// every Space and over full-screen apps; macOS draws its backdrop.
fn new_panel(
    mtm: MainThreadMarker,
    scheme: &SchemeHandler,
) -> (Retained<PulsePanel>, Retained<WKWebView>, Retained<WebDelegate>) {
    let style =
        NSWindowStyleMask::Borderless | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::NonactivatingPanel;
    let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(PANEL_WIDTH - 1.0, PANEL_HEIGHT - 1.0));
    let panel = PulsePanel::new(mtm, rect, style);
    panel.setFloatingPanel(false);
    panel.setBecomesKeyOnlyIfNeeded(false);
    panel.setHidesOnDeactivate(false);
    panel.setTitle(&ns("Pulsewise"));
    let content = NSView::initWithFrame(NSView::alloc(mtm), rect);
    content.setWantsLayer(true);
    if let Some(layer) = content.layer() {
        unsafe {
            let () = msg_send![&*layer, setCornerRadius: 12.0f64];
            let () = msg_send![&*layer, setMasksToBounds: true];
        }
    }
    prepare_window(&panel, &content);
    let delegate = WebDelegate::new(mtm, None);
    panel.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(PANEL_WIDTH, PANEL_HEIGHT));
    let view = new_web_view(mtm, scheme, frame, &delegate, "/");
    content.addSubview(&view);
    let effect = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), content.bounds());
    effect.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    effect.setState(NSVisualEffectState::Active);
    content.addSubview_positioned_relativeTo(&effect, NSWindowOrderingMode::Below, None);
    panel.setLevel(NSFloatingWindowLevel);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    (panel, view, delegate)
}

fn new_detail(mtm: MainThreadMarker, ui: &Ui, path: &str) -> Detail {
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    let (width, height) = (720.0, 620.0);
    let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width - 1.0, height - 1.0));
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect,
            style,
            objc2_app_kit::NSBackingStoreType::Buffered,
            false,
        )
    };
    let content = NSView::initWithFrame(NSView::alloc(mtm), rect);
    prepare_window(&window, &content);
    let delegate = WebDelegate::new(mtm, Some(ui.scanner.clone()));
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height));
    let view = new_web_view(mtm, &ui.scheme, frame, &delegate, path);
    content.addSubview(&view);
    window.setTitle(&ns("Pulsewise"));
    window.setIdentifier(Some(&ns(DETAIL_WINDOW_NAME)));
    // the title bar keeps the native controls and shows the page's header
    let min = NSSize::new(560.0, 440.0);
    window.setContentMinSize(window.contentRectForFrameRect(NSRect::new(NSPoint::new(0.0, 0.0), min)).size);
    window.setMinSize(min);
    window.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenPrimary);
    window.setTitlebarAppearsTransparent(true);
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setStyleMask(window.styleMask() | NSWindowStyleMask::FullSizeContentView);
    center(mtm, &window);
    Detail { window, view, _delegate: delegate }
}

fn center(mtm: MainThreadMarker, window: &NSWindow) {
    let Some(screen) = window.screen().or_else(|| NSScreen::mainScreen(mtm)) else { return };
    let visible = screen.visibleFrame();
    let frame = window.frame();
    let x = visible.origin.x + (visible.size.width - frame.size.width) / 2.0;
    let y = visible.origin.y + (visible.size.height - frame.size.height) / 2.0;
    window.setFrame_display(NSRect::new(NSPoint::new(x, y), frame.size), true);
}

fn show_window(window: &NSWindow) {
    window.makeKeyAndOrderFront(None);
    window.setHasShadow(true);
}

fn focus_window(mtm: MainThreadMarker, window: &NSWindow) {
    let app = NSApplication::sharedApplication(mtm);
    if !app.isActive() {
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
    window.makeKeyAndOrderFront(None);
    window.makeKeyWindow();
}

/// A detail page loaded: show the window it is in.
fn show_detail(window: &NSWindow) {
    let window = dispatch2::MainThreadBound::new(window.retain(), MainThreadMarker::from(window));
    main_async(move |mtm| {
        let window = window.get(mtm);
        show_window(window);
        focus_window(mtm, window);
    });
}

fn detail_closed(window: &NSWindow) {
    let closing = window as *const NSWindow as usize;
    main_async(move |_| {
        with_ui(|ui| {
            if ui.detail.as_ref().is_some_and(|d| Retained::as_ptr(&d.window) as usize == closing) {
                ui.detail = None;
            }
        });
    });
}

fn open_detail_window(mtm: MainThreadMarker, path: &str) {
    let Some((panel, existing)) =
        with_ui(|ui| (ui.panel.clone(), ui.detail.as_ref().map(|d| (d.window.clone(), d.view.clone()))))
    else {
        return;
    };
    if panel.isVisible() {
        panel.orderOut(None);
    }
    if let Some((window, view)) = existing {
        let quoted = serde_json::to_string(path).unwrap_or_default();
        exec_js(&view, &format!("if (location.pathname !== {quoted}) location.assign({quoted})"));
        // Restore: out of the Dock, out of full screen, or unzoomed.
        if window.isMiniaturized() {
            window.deminiaturize(None);
        } else if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
            window.toggleFullScreen(None);
        } else if window.isZoomed() {
            window.zoom(None);
        }
        show_window(&window);
        focus_window(mtm, &window);
        return;
    }
    // shown once the page has loaded
    with_ui(|ui| {
        let detail = new_detail(mtm, ui, path);
        ui.detail = Some(detail);
    });
}

fn exec_js(view: &WKWebView, js: &str) {
    unsafe { view.evaluateJavaScript_completionHandler(&ns(js), None) };
}

/// An existing WKWebView may not refresh prefers-reduced-motion after the
/// system setting changes, so the page is told.
fn send_reduced_motion(view: &WKWebView) {
    let reduce = system::reduce_motion();
    exec_js(view, &format!("window.dispatchEvent(new CustomEvent('pulsewise:reduced-motion', {{detail:{reduce}}}))"));
}

// ---- the menu bar item ----

fn refresh_tray(ui: &mut Ui, snap: &Snapshot) {
    let (bars, tip) = tray_presentation(snap, ui.selected, ui.loc);
    let Some(button) = ui.status_item.button(MainThreadMarker::from(&*ui.target)) else { return };
    if ui.shown_bars != Some(bars) {
        ui.shown_bars = Some(bars);
        let png = ui.renderer.png(bars);
        let data = NSData::with_bytes(&png);
        if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
            let thickness = NSStatusBar::systemStatusBar().thickness();
            image.setSize(NSSize::new(thickness, thickness));
            image.setTemplate(true);
            button.setImage(Some(&image));
            button.setImagePosition(NSCellImagePosition::ImageLeading);
        }
    }
    if tip != ui.shown_tip {
        button.setToolTip(Some(&ns(&tip)));
        ui.shown_tip = tip;
    }
}

/// The NSEvent type of the click, with a right button held counted as a
/// right click, as Wails did for the ones that arrive as something else.
fn click_is_right(mtm: MainThreadMarker) -> bool {
    let app = NSApplication::sharedApplication(mtm);
    match app.currentEvent().map(|e| e.r#type()) {
        Some(NSEventType::LeftMouseDown) => false,
        Some(NSEventType::RightMouseDown) => true,
        _ => NSEvent::pressedMouseButtons() & (1 << 1) != 0,
    }
}

fn status_item_clicked(mtm: MainThreadMarker) {
    if click_is_right(mtm) {
        right_click(mtm);
    } else {
        toggle_panel(mtm);
    }
}

fn toggle_panel(mtm: MainThreadMarker) {
    let Some((panel, item)) = with_ui(|ui| (ui.panel.clone(), ui.status_item.clone())) else { return };
    if panel.isVisible() {
        panel.orderOut(None);
        return;
    }
    position_panel(mtm, &item, &panel);
    // a non-activating panel comes forward without activating the app
    panel.orderFrontRegardless();
    panel.setHasShadow(true);
    panel.orderFrontRegardless();
    panel.makeKeyWindow();
}

/// Centers the panel under the icon, inside the screen, just below the menu bar.
fn position_panel(mtm: MainThreadMarker, item: &NSStatusItem, panel: &NSWindow) {
    let Some(button) = item.button(mtm) else { return };
    let Some(bar) = button.window() else { return };
    let frame = bar.convertRectToScreen(button.frame());
    let Some(screen) = bar.screen().or_else(|| NSScreen::mainScreen(mtm)) else { return };
    let scale = screen.backingScaleFactor();
    let mut window = panel.frame();
    let screen_frame = screen.frame();
    let mut x = frame.origin.x + (frame.size.width - window.size.width) / 2.0;
    if x + window.size.width > screen_frame.origin.x + screen_frame.size.width {
        x = screen_frame.origin.x + screen_frame.size.width - window.size.width;
    }
    if x < screen_frame.origin.x {
        x = screen_frame.origin.x;
    }
    let visible = screen.visibleFrame();
    let y = visible.origin.y + visible.size.height - window.size.height - TRAY_WINDOW_OFFSET * scale;
    window.origin = NSPoint::new(x, y);
    panel.setFrame_display_animate(window, true, false);
    panel.setLevel(NSPopUpMenuWindowLevel);
}

/// Hides the panel, refreshes Open at Login, which System Settings can
/// change behind the app's back, and opens the menu.
fn right_click(mtm: MainThreadMarker) {
    let Some((panel, item, menu)) = with_ui(|ui| {
        sync_login(ui);
        (ui.panel.clone(), ui.status_item.clone(), ui.menu.clone())
    }) else {
        return;
    };
    if panel.isVisible() {
        panel.orderOut(None);
    }
    let bound = dispatch2::MainThreadBound::new((item, menu), mtm);
    main_async(move |mtm| {
        let (item, menu) = bound.get(mtm);
        open_menu(mtm, item, menu);
    });
}

/// Opens the menu with native tracking: a mouse-down on the button while
/// it holds the menu highlights it and blocks until the menu closes.
fn open_menu(mtm: MainThreadMarker, item: &NSStatusItem, menu: &NSMenu) {
    let Some(button) = item.button(mtm) else { return };
    let Some(window) = button.window() else { return };
    item.setMenu(Some(menu));
    let frame = button.convertRect_toView(button.bounds(), None);
    let location = NSPoint::new(frame.origin.x + frame.size.width / 2.0, frame.origin.y + frame.size.height / 2.0);
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseDown,
        location,
        NSEventModifierFlags::empty(),
        NSProcessInfo::processInfo().systemUptime(),
        window.windowNumber(),
        None,
        0,
        1,
        1.0,
    );
    if let Some(event) = event {
        button.mouseDown(&event);
    }
    item.setMenu(None);
}

// ---- the menu ----

fn menu_item(mtm: MainThreadMarker, title: &str, action: Option<Sel>, key: &str) -> Retained<NSMenuItem> {
    unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns(title), action, &ns(key)) }
}

fn target_item(mtm: MainThreadMarker, title: &str, action: Sel, target: &Target) -> Retained<NSMenuItem> {
    let item = menu_item(mtm, title, Some(action), "");
    unsafe { item.setTarget(Some(target)) };
    item
}

fn build_menu(
    mtm: MainThreadMarker,
    msg: &GuiMessages,
    loc: Locale,
    target: &Target,
    with_updates: bool,
    login: bool,
) -> (Retained<NSMenu>, Vec<MenuCheck>, Option<MenuCheck>) {
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let display = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns(msg.menu_display));
    display.setAutoenablesItems(false);
    let mut metrics = Vec::new();
    for (i, option) in TRAY_OPTIONS.iter().enumerate() {
        let item = target_item(mtm, option.label(loc), sel!(metricClicked:), target);
        item.setTag(i as isize);
        display.addItem(&item);
        metrics.push(MenuCheck(item));
    }
    display.addItem(&NSMenuItem::separatorItem(mtm));
    let keep = menu_item(mtm, msg.keep_at_least_one, None, "");
    keep.setEnabled(false);
    display.addItem(&keep);
    display.addItem(&target_item(mtm, msg.restore_defaults, sel!(restoreDefaults:), target));
    let display_item = menu_item(mtm, msg.menu_display, None, "");
    display_item.setSubmenu(Some(&display));
    menu.addItem(&display_item);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    let mut login_item = None;
    if with_updates {
        if login {
            let item = target_item(mtm, msg.open_at_login, sel!(loginClicked:), target);
            menu.addItem(&item);
            login_item = Some(MenuCheck(item));
        }
        menu.addItem(&target_item(mtm, msg.check_for_updates, sel!(checkForUpdates:), target));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
    }
    menu.addItem(&target_item(mtm, msg.quit_app, sel!(quitPulsewise:), target));
    (menu, metrics, login_item)
}

/// The application menu, never shown for a menu bar extra, still gives
/// the windows their key equivalents: copy and paste, close, reload, quit.
fn build_main_menu(mtm: MainThreadMarker, target: &Target) -> Retained<NSMenu> {
    let main = NSMenu::new(mtm);
    let mods = |item: &NSMenuItem, m: NSEventModifierFlags| item.setKeyEquivalentModifierMask(m);
    let cmd = NSEventModifierFlags::Command;
    let submenu = |title: &str, items: Vec<Retained<NSMenuItem>>| {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns(title));
        for item in &items {
            menu.addItem(item);
        }
        let item = menu_item(mtm, title, None, "");
        item.setSubmenu(Some(&menu));
        main.addItem(&item);
    };
    let sep = || NSMenuItem::separatorItem(mtm);

    let hide_others = menu_item(mtm, "Hide Others", Some(sel!(hideOtherApplications:)), "h");
    mods(&hide_others, cmd | NSEventModifierFlags::Option);
    let quit = menu_item(mtm, "Quit Pulsewise", Some(sel!(quitPulsewise:)), "q");
    unsafe { quit.setTarget(Some(target)) };
    submenu(
        "Pulsewise",
        vec![
            menu_item(mtm, "About Pulsewise", Some(sel!(orderFrontStandardAboutPanel:)), ""),
            sep(),
            menu_item(mtm, "Hide Pulsewise", Some(sel!(hide:)), "h"),
            hide_others,
            menu_item(mtm, "Show All", Some(sel!(unhideAllApplications:)), ""),
            sep(),
            quit,
        ],
    );
    submenu("File", vec![menu_item(mtm, "Close Window", Some(sel!(performClose:)), "w")]);
    let redo = menu_item(mtm, "Redo", Some(sel!(redo:)), "z");
    mods(&redo, cmd | NSEventModifierFlags::Shift);
    let paste_style = menu_item(mtm, "Paste and Match Style", Some(sel!(pasteAsPlainText:)), "v");
    mods(&paste_style, cmd | NSEventModifierFlags::Option | NSEventModifierFlags::Shift);
    submenu(
        "Edit",
        vec![
            menu_item(mtm, "Undo", Some(sel!(undo:)), "z"),
            redo,
            sep(),
            menu_item(mtm, "Cut", Some(sel!(cut:)), "x"),
            menu_item(mtm, "Copy", Some(sel!(copy:)), "c"),
            menu_item(mtm, "Paste", Some(sel!(paste:)), "v"),
            paste_style,
            menu_item(mtm, "Delete", Some(sel!(delete:)), ""),
            menu_item(mtm, "Select All", Some(sel!(selectAll:)), "a"),
        ],
    );
    let force = menu_item(mtm, "Force Reload", Some(sel!(reloadFromOrigin:)), "r");
    mods(&force, cmd | NSEventModifierFlags::Shift);
    let fullscreen = menu_item(mtm, "Toggle Full Screen", Some(sel!(toggleFullScreen:)), "f");
    mods(&fullscreen, cmd | NSEventModifierFlags::Control);
    submenu("View", vec![menu_item(mtm, "Reload", Some(sel!(reload:)), "r"), force, sep(), fullscreen]);
    submenu(
        "Window",
        vec![
            menu_item(mtm, "Minimize", Some(sel!(performMiniaturize:)), "m"),
            menu_item(mtm, "Zoom", Some(sel!(performZoom:)), ""),
            sep(),
            menu_item(mtm, "Bring All to Front", Some(sel!(arrangeInFront:)), ""),
        ],
    );
    main
}

fn apply_selection(next: TrayMetrics) {
    let saved = with_ui(|ui| {
        if let Err(err) = preferences::save_tray_metrics(&ui.prefs_path, next) {
            logf!("pulsewise: save tray preferences: {err}");
            super::sync_tray_menu(&mut ui.metric_items, ui.selected);
            return Some(ui.msg);
        }
        ui.selected = next;
        super::sync_tray_menu(&mut ui.metric_items, ui.selected);
        let snap = ui.sampler.latest();
        refresh_tray(ui, &snap);
        None
    });
    if let Some(Some(msg)) = saved {
        show_error(msg.save_prefs_err_title, msg.save_prefs_err_msg);
    }
}

fn metric_clicked(tag: isize) {
    main_async(move |_| {
        let Some(option) = usize::try_from(tag).ok().and_then(|i| TRAY_OPTIONS.get(i)) else { return };
        if let Some(next) = with_ui(|ui| ui.selected.toggle(option.metric)) {
            apply_selection(next);
        }
    });
}

fn restore_defaults() {
    main_async(|_| apply_selection(DEFAULT_TRAY_METRICS));
}

fn check_for_updates() {
    if let Some(updater) = with_ui(|ui| ui.updater.clone()) {
        std::thread::spawn(move || updater.check());
    }
}

// ---- Open at Login ----

/// Queues the dialogs, so none runs while the state is borrowed.
struct Prompt {
    msg: &'static GuiMessages,
}

impl LoginPrompt for Prompt {
    fn confirm_open_settings(&mut self) {
        let msg = self.msg;
        main_async(move |mtm| {
            let open = run_alert(
                mtm,
                NSAlertStyle::Informational,
                msg.login_approval_title,
                msg.login_approval_msg,
                &[msg.login_cancel_btn, msg.login_open_settings_btn],
            );
            if open == Some(1) {
                if let Err(err) = system::SmDriver.open_system_settings() {
                    logf!("pulsewise: open login items settings: {err}");
                    show_error(msg.login_open_settings_err_title, msg.login_open_settings_err_msg);
                }
            }
        });
    }

    fn show_error(&mut self, title: &str, message: &str) {
        show_error(title, message);
    }
}

fn sync_login(ui: &mut Ui) {
    let item = ui.login_item.as_mut().map(|i| i as &mut dyn CheckItem);
    loginitem::sync_login_item(item, &system::SmDriver, ui.msg);
}

fn login_clicked() {
    main_async(|_| {
        with_ui(|ui| {
            let msg = ui.msg;
            if let Some(item) = ui.login_item.as_mut() {
                loginitem::toggle_login_item(item, &mut system::SmDriver, &mut Prompt { msg }, msg);
            }
        });
    });
}

// ---- dialogs ----

/// Runs an alert. Buttons go right to left, as NSAlert adds them: the
/// first is the cancel button (Escape), the last the default (Return).
/// Returns the index of the button pressed.
fn run_alert(
    mtm: MainThreadMarker,
    style: NSAlertStyle,
    title: &str,
    message: &str,
    buttons: &[&str],
) -> Option<usize> {
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(style);
    alert.setMessageText(&ns(title));
    alert.setInformativeText(&ns(message));
    let icon =
        if style == NSAlertStyle::Informational { unsafe { NSImageNameInfo } } else { unsafe { NSImageNameCaution } };
    if let Some(image) = NSImage::imageNamed(icon) {
        unsafe { alert.setIcon(Some(&image)) };
    }
    for (i, label) in buttons.iter().enumerate() {
        let button = alert.addButtonWithTitle(&ns(label));
        let key = if i + 1 == buttons.len() {
            "\r"
        } else if i == 0 {
            "\u{1b}"
        } else {
            ""
        };
        button.setKeyEquivalent(&ns(key));
    }
    let response = alert.runModal();
    let first = objc2_app_kit::NSAlertFirstButtonReturn;
    usize::try_from(response - first).ok().filter(|&i| i < buttons.len().max(1))
}

fn show_error(title: &str, message: &str) {
    let (title, message) = (title.to_string(), message.to_string());
    main_async(move |mtm| {
        run_alert(mtm, NSAlertStyle::Critical, &title, &message, &[]);
    });
}

// ---- lifecycle ----

/// Cancels the samplers; a downloaded update not yet restarted into goes
/// in on the way out, so the next launch is the new version.
fn shutdown() {
    let state = with_ui(|ui| {
        if std::mem::replace(&mut ui.shut_down, true) {
            return None;
        }
        Some((ui.ctx.clone(), ui.updater.clone()))
    });
    if let Some(Some((ctx, updater))) = state {
        ctx.cancel();
        updater.quitting();
    }
}

fn quit(mtm: MainThreadMarker) {
    shutdown();
    NSApplication::sharedApplication(mtm).terminate(None);
}

/// Starts the app and blocks until it quits.
///
/// It sets no app icon: a menu bar extra shows it nowhere, and the Finder's
/// icon is the .app bundle's job (build/icon).
pub fn run() -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("the menu bar app must start on the main thread")?;
    let loc = panel::system_locale();
    let msg = messages_for_locale(loc);
    let ctx = Context::new();
    let sampler = Sampler::new(Duration::from_secs(1));
    let scanner = DiskScanner::new(&ctx);
    let updater = Updater::new(&ctx, msg.admin_update_prompt);
    let mut selected = DEFAULT_TRAY_METRICS;
    let prefs_path = match preferences::tray_preferences_path() {
        Ok(path) => {
            match preferences::load_tray_metrics(&path) {
                Ok(s) => selected = s,
                Err((_, err)) => logf!("pulsewise: tray preferences: {err}"),
            }
            path
        }
        Err(err) => {
            logf!("pulsewise: tray preferences: {err}");
            String::new()
        }
    };

    let app = NSApplication::sharedApplication(mtm);
    // a menu bar extra: no Dock icon, no Command-Tab
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let app_delegate = AppDelegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*app_delegate)));
    let target = Target::new(mtm);
    app.setMainMenu(Some(&build_main_menu(mtm, &target)));

    let host: Arc<dyn Host> = Arc::new(NativeHost { msg });
    let updates: Arc<dyn panel::Updates> = Arc::new(updater.clone());
    let disk: Arc<dyn panel::DiskScannerApi> = Arc::new(scanner.clone());
    scheme::set_handler(Arc::new(Handler::new(host, sampler.clone(), Some(disk), Some(updates), loc)));
    let scheme = SchemeHandler::new(mtm);
    let (panel, panel_view, panel_delegate) = new_panel(mtm, &scheme);

    let status_item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = status_item.button(mtm) {
        unsafe {
            button.setTarget(Some(&target));
            button.setAction(Some(sel!(statusItemClicked:)));
        }
        button.sendActionOn(NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown);
    }
    let with_updates = updater.status().state != update::State::Off;
    let login = system::SmDriver.available();
    let (menu, metric_items, login_item) = build_menu(mtm, msg, loc, &target, with_updates, login);

    let samples = sampler.subscribe(&ctx);
    let first = samples.recv().unwrap_or_default();
    UI.with(|ui| {
        *ui.borrow_mut() = Some(Ui {
            loc,
            msg,
            ctx: ctx.clone(),
            sampler: sampler.clone(),
            scanner,
            updater: updater.clone(),
            scheme,
            target,
            panel,
            panel_view,
            _panel_delegate: panel_delegate,
            detail: None,
            status_item,
            menu,
            metric_items,
            login_item,
            renderer: TrayRenderer::new(),
            shown_bars: None,
            shown_tip: String::new(),
            selected,
            prefs_path,
            shut_down: false,
        });
    });
    with_ui(|ui| {
        refresh_tray(ui, &first);
        super::sync_tray_menu(&mut ui.metric_items, ui.selected);
        sync_login(ui);
    });

    let motion = RcBlock::new(|_: std::ptr::NonNull<NSNotification>| {
        if let Some(view) = with_ui(|ui| ui.panel_view.clone()) {
            send_reduced_motion(&view);
        }
    });
    let observer = unsafe {
        NSWorkspace::sharedWorkspace().notificationCenter().addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
            None,
            Some(&NSOperationQueue::mainQueue()),
            &motion,
        )
    };

    {
        let (sampler, ctx) = (sampler.clone(), ctx.clone());
        std::thread::spawn(move || sampler.run(&ctx));
    }
    std::thread::spawn(move || {
        for snap in samples {
            main_async(move |_| {
                with_ui(|ui| refresh_tray(ui, &snap));
            });
        }
    });
    {
        let updater = updater.clone();
        std::thread::spawn(move || updater.run());
    }

    app.run();

    unsafe { NSWorkspace::sharedWorkspace().notificationCenter().removeObserver(observer.as_ref()) };
    shutdown();
    drop(app_delegate);
    Ok(())
}
