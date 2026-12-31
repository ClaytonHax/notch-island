//! Settings storage, the Settings window, Claude Code hooks, login item and uninstall.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{json, Value};
use std::path::PathBuf;

use crate::apps::AppId;
use crate::ActionTarget;

pub const TAG_QUIT: isize = 100;
pub const TAG_UNINSTALL: isize = 101;
const LABEL: &str = "com.clayton.dynamicisland";

fn home() -> PathBuf { PathBuf::from(std::env::var("HOME").unwrap_or_default()) }
pub fn support_dir() -> PathBuf { home().join("Library/Application Support/DynamicIsland") }
fn agent_path() -> PathBuf { home().join(format!("Library/LaunchAgents/{LABEL}.plist")) }
fn exe() -> String { std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default() }
fn ns(s: &str) -> Retained<NSString> { NSString::from_str(s) }

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Settings {
    pub expanded_scale: f64,
    pub model: String,
    pub smart_screen: bool,
    pub haptics: bool,
    pub login: bool,
    pub last_five: f64,
    pub last_week: f64,
    pub auto_send: bool,
    /// Island apps in display order, with on/off.
    pub apps: Vec<(AppId, bool)>,
    /// Tab the island opens on (key of an AppId).
    pub last_app: String,
    /// Show what's playing in the closed notch (art + bars).
    pub music_live: bool,
    /// Drop new notifications down from the notch.
    pub notif_banners: bool,
    /// Apps that stay open after you click in them (until Esc or a click elsewhere).
    /// Apps not listed close as soon as the pointer leaves, even after a click.
    pub sticky: Vec<AppId>,
    /// Layout: panel width, tab placement, list length, corner shape.
    pub layout: LayoutPrefs,
    /// Your own buttons on an app's tab, set by hand in settings.json (kept as written):
    /// {"web:artex": [{"label": "Start ARTEX", "run": "artex"}]}
    pub commands: Value,
}

/// How the open island is laid out (Settings → Layout).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LayoutPrefs {
    /// 0 narrow, 1 regular, 2 wide, 3 extra wide.
    pub width: u8,
    /// 0 automatic (beside the notch when they fit, else below), 1 always below, 2 hidden.
    pub tabs: u8,
    /// List rows: 0 = standard (3 notifications / events, 4 app rows), else that many (2…6).
    pub rows: u8,
    /// 0 round, 1 soft, 2 square.
    pub corners: u8,
    /// Reaction delays and open / close animation: 0 slow, 1 standard, 2 fast, 3 very fast.
    pub speed: u8,
    /// How far into the notch the pointer must go to open it: 0 just near it, 1 at its edge,
    /// 2 halfway in, 3 at the very top of the screen.
    pub hover: u8,
    /// How far the pointer must move off the open island to close it: 0 barely, 1 a little,
    /// 2 further, 3 far.
    pub leave: u8,
}

impl Default for LayoutPrefs { fn default() -> Self { LayoutPrefs { width: 1, tabs: 0, rows: 0, corners: 0, speed: 1, hover: 1, leave: 1 } } }

impl LayoutPrefs {
    pub const WIDTHS: [(&'static str, f64); 4] = [("Narrow", 420.0), ("Regular", 500.0), ("Wide", 580.0), ("Extra wide", 680.0)];
    pub const TABS: [&'static str; 4] = ["Automatic", "Below the notch", "Hidden (Tab or ⌘1–9)", "Left of the notch"];
    /// Index in `TABS` (appended last so saved settings keep their meaning).
    pub const TABS_LEFT: u8 = 3;
    pub const ROWS: [(&'static str, u8); 4] = [("Short · 2 rows", 2), ("Standard", 0), ("Long · 5 rows", 5), ("Extra long · 6 rows", 6)];
    pub const CORNERS: [(&'static str, f64); 3] = [("Round", 1.0), ("Soft", 0.6), ("Square", 0.3)];
    pub const SPEEDS: [(&'static str, f64); 4] = [("Slow", 0.6), ("Standard", 1.0), ("Fast", 1.5), ("Very fast", 2.2)];
    pub const HOVERS: [&'static str; 4] = ["High · just near it", "Standard · at the edge", "Low · halfway in", "Very low · top edge"];
    pub const LEAVES: [(&'static str, f64); 4] = [("High · just off it", 2.0), ("Standard", 12.0), ("Low · further away", 45.0), ("Very low · far away", 100.0)];
    pub const MAX_ROWS: usize = 6;
    pub fn base_width(&self) -> f64 { Self::WIDTHS[(self.width as usize).min(3)].1 }
    pub fn corner_k(&self) -> f64 { Self::CORNERS[(self.corners as usize).min(2)].1 }
    /// How much faster than standard the island opens and closes.
    pub fn speed_k(&self) -> f64 { Self::SPEEDS[(self.speed as usize).min(3)].1 }
    /// Hover area of the closed notch, as (extra width per side, extra height below) for a notch
    /// of this size. Negative values mean the pointer has to go further in.
    pub fn hover_pad(&self, w: f64, h: f64) -> (f64, f64) {
        match self.hover { 0 => (12.0, 12.0), 2 => (-0.10 * w, -0.5 * h), 3 => (-0.15 * w, 4.0 - h), _ => (2.0, 2.0) }
    }
    /// Seconds the pointer must rest on the notch before it opens, and stay away before it closes.
    pub fn hover_delays(&self) -> (f64, f64) {
        match self.speed { 0 => (0.22, 0.40), 2 => (0.06, 0.10), 3 => (0.0, 0.03), _ => (0.13, 0.22) }
    }
    /// Margin around the open island (points) the pointer can stray into without closing it.
    pub fn leave_pad(&self) -> f64 { Self::LEAVES[(self.leave as usize).min(3)].1 }
    /// Rows a list shows, given its standard length.
    pub fn rows(&self, standard: usize) -> usize { if self.rows == 0 { standard } else { (self.rows as usize).clamp(2, Self::MAX_ROWS) } }
}

/// How an app's panel closes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CloseMode {
    /// Closes when the pointer moves away, even after a click.
    Leave,
    /// A click keeps it open until Esc or a click elsewhere.
    ClickAway,
}

/// AI apps stay put after a click (you're typing); the others get out of the way.
pub fn default_sticky() -> Vec<AppId> { AppId::BUILTIN.iter().copied().filter(|a| a.is_ai()).collect() }

pub fn default_apps() -> Vec<(AppId, bool)> {
    AppId::DEFAULTS.iter().map(|&a| (a, matches!(a, AppId::Claude | AppId::Music))).collect()
}

impl Default for Settings {
    fn default() -> Self {
        Settings { expanded_scale: DEFAULT_SCALE, model: "sonnet".into(), smart_screen: true, haptics: true, login: false,
                   last_five: -1.0, last_week: -1.0, auto_send: true,
                   apps: default_apps(), last_app: "claude".into(), music_live: true, notif_banners: true,
                   sticky: default_sticky(), layout: LayoutPrefs::default(), commands: Value::Null }
    }
}

impl Settings {
    pub fn load() -> Settings {
        let mut s = Settings::default();
        if let Ok(txt) = std::fs::read_to_string(support_dir().join("settings.json")) {
            if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                let f = |k: &str, d: f64| v[k].as_f64().unwrap_or(d);
                let b = |k: &str, d: bool| v[k].as_bool().unwrap_or(d);
                s.expanded_scale = f("expanded_scale", s.expanded_scale).clamp(0.7, 1.3);
                if let Some(m) = v["model"].as_str() { if ["haiku", "sonnet", "opus"].contains(&m) { s.model = m.into(); } }
                s.smart_screen = b("smart_screen", s.smart_screen);
                s.haptics = b("haptics", s.haptics);
                s.login = b("login", s.login);
                s.last_five = f("last_five", -1.0);
                s.last_week = f("last_week", -1.0);
                s.auto_send = b("auto_send", true);
                s.music_live = b("music_live", true);
                s.notif_banners = b("notif_banners", true);
                s.commands = v["commands"].clone();
                let l = &v["layout"];
                let u = |k: &str, d: u8, max: u8| l[k].as_u64().map(|x| (x as u8).min(max)).unwrap_or(d);
                s.layout = LayoutPrefs { width: u("width", 1, 3), tabs: u("tabs", 0, 3), rows: u("rows", 0, 6), corners: u("corners", 0, 2), speed: u("speed", 1, 3), hover: u("hover", 1, 3), leave: u("leave", 1, 3) };
                if s.layout.rows == 1 { s.layout.rows = 2; }
                if let Some(arr) = v["sticky"].as_array() {
                    s.sticky = arr.iter().filter_map(|k| AppId::from_key(k.as_str()?)).collect();
                }
                if let Some(k) = v["last_app"].as_str() { if AppId::from_key(k).is_some() { s.last_app = k.into(); } }
                if let Some(arr) = v["apps"].as_array() {
                    let mut apps: Vec<(AppId, bool)> = arr.iter().filter_map(|e| {
                        Some((AppId::from_key(e["id"].as_str()?)?, e["on"].as_bool().unwrap_or(true)))
                    }).collect();
                    let mut seen = std::collections::HashSet::new();
                    apps.retain(|a| seen.insert(a.0));
                    // ChatGPT / Perplexity / Sabine used to be listed for everyone; now they're added from the
                    // library, so drop them unless they were switched on (i.e. actually chosen)
                    apps.retain(|a| a.1 || !AppId::LIBRARY_BUILTINS.contains(&a.0));
                    // the defaults are always there (new ones show up at the end, off)
                    for a in AppId::DEFAULTS { if !apps.iter().any(|x| x.0 == a) { apps.push((a, false)); } }
                    s.apps = apps;
                }
            }
        }
        s
    }

    /// The (label, shell command) buttons for an app, at most 3.
    pub fn commands_for(&self, key: &str) -> Vec<(String, String)> {
        self.commands[key].as_array().map(|a| a.iter().filter_map(|c| Some((c["label"].as_str()?.to_string(), c["run"].as_str()?.to_string()))).take(3).collect()).unwrap_or_default()
    }

    pub fn close_mode(&self, a: AppId) -> CloseMode {
        if self.sticky.contains(&a) { CloseMode::ClickAway } else { CloseMode::Leave }
    }
    pub fn set_close_mode(&mut self, a: AppId, m: CloseMode) {
        self.sticky.retain(|x| *x != a);
        if m == CloseMode::ClickAway { self.sticky.push(a); }
        let apps = self.apps.clone();
        self.sticky.sort_by_key(|x| apps.iter().position(|y| y.0 == *x).unwrap_or(usize::MAX));
    }

    /// Appends an app (switched on) if it isn't there yet. Returns true if it was added.
    pub fn add_app(&mut self, id: AppId) -> bool {
        if self.apps.iter().any(|a| a.0 == id) || self.apps.len() >= MAX_APPS { return false; }
        self.apps.push((id, true));
        true
    }

    /// Enabled apps, in order.
    pub fn enabled(&self) -> Vec<AppId> { self.apps.iter().filter(|a| a.1).map(|a| a.0).collect() }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(support_dir());
        let v = json!({
            "expanded_scale": self.expanded_scale, "model": self.model, "smart_screen": self.smart_screen,
            "haptics": self.haptics, "login": self.login, "last_five": self.last_five, "last_week": self.last_week, "auto_send": self.auto_send,
            "music_live": self.music_live, "notif_banners": self.notif_banners, "last_app": self.last_app,
            "sticky": self.sticky.iter().map(|a| a.key()).collect::<Vec<_>>(),
            "commands": self.commands,
            "layout": {"width": self.layout.width, "tabs": self.layout.tabs, "rows": self.layout.rows, "corners": self.layout.corners, "speed": self.layout.speed, "hover": self.layout.hover, "leave": self.layout.leave},
            "apps": self.apps.iter().map(|(a, on)| json!({"id": a.key(), "on": on})).collect::<Vec<_>>(),
        });
        let _ = std::fs::write(support_dir().join("settings.json"), serde_json::to_string_pretty(&v).unwrap());
    }
}

// ---------------------------------------------------------------------------
// Settings window
// ---------------------------------------------------------------------------

/// Reorder / toggle / access-button tags. App rows use slot index: TOGGLE + i, UP + i, DOWN + i.
pub const TAG_CHECK_UPDATES: isize = 120;
pub const TAG_INSTALL_UPDATE: isize = 121;
pub const TAG_ADD_APPS: isize = 130;
pub const TAG_LAYOUT: isize = 140;
pub const TAG_LAYOUT_RESET: isize = 141;
/// Recommended size: at 90% the app tabs fit beside the notch (no extra row), so the open island is
/// shorter and tighter while text stays readable. 100% felt large; below ~80% the hint line gets cramped.
pub const DEFAULT_SCALE: f64 = 0.9;
/// Most apps the island can hold (slot tags are base + 0..99).
pub const MAX_APPS: usize = 90;
pub const TAG_NOTIF_ACCESS: isize = 110;
pub const TAG_CAL_ACCESS: isize = 111;
pub const TAG_APP_TOGGLE_BASE: isize = 200;
pub const TAG_APP_UP_BASE: isize = 300;
pub const TAG_APP_DOWN_BASE: isize = 400;
/// Close-mode popups: TAG_CLOSE_BASE + index in settings.apps.
pub const TAG_CLOSE_BASE: isize = 500;
/// Remove buttons on custom app rows: TAG_APP_REMOVE_BASE + slot.
pub const TAG_APP_REMOVE_BASE: isize = 600;
const TAG_OPT: isize = 10;

const W: f64 = 520.0;
const H: f64 = 700.0;
const M: f64 = 20.0; // side margin
const CW: f64 = W - 2.0 * M; // card width
const ROW: f64 = 52.0;
const SLIDER_ROW: f64 = 56.0;
const BAR: f64 = 60.0; // bottom bar height

fn r(x: f64, y: f64, w: f64, h: f64) -> NSRect { NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)) }

fn label(mtm: MainThreadMarker, text: &str, size: f64, semibold: bool, secondary: bool, f: NSRect) -> Retained<NSTextField> {
    unsafe {
        let l = NSTextField::labelWithString(&ns(text), mtm);
        let font = if semibold { NSFont::systemFontOfSize_weight(size, NSFontWeightSemibold) } else { NSFont::systemFontOfSize(size) };
        l.setFont(Some(&font));
        if secondary { l.setTextColor(Some(&NSColor::secondaryLabelColor())); }
        l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        l.setFrame(f);
        l
    }
}

fn hairline(mtm: MainThreadMarker, x: f64, y: f64, w: f64) -> Retained<NSBox> {
    unsafe {
        let b = NSBox::new(mtm);
        b.setBoxType(NSBoxType::Separator);
        b.setFrame(r(x, y, w, 1.0));
        b
    }
}

/// Rounded card whose rows are added to its content view (local coords, y up).
fn card(mtm: MainThreadMarker, y: f64, h: f64, dh: f64) -> Retained<NSBox> {
    unsafe {
        let c = NSBox::new(mtm);
        c.setBoxType(NSBoxType::Custom);
        c.setTitlePosition(NSTitlePosition::NoTitle);
        c.setBorderWidth(0.5);
        c.setCornerRadius(10.0);
        c.setBorderColor(&NSColor::separatorColor());
        c.setFillColor(&NSColor::controlBackgroundColor().colorWithAlphaComponent(0.55));
        c.setContentViewMargins(NSSize::new(0.0, 0.0));
        c.setFrame(r(M, dh - y - h, CW, h));
        c
    }
}

fn switch(mtm: MainThreadMarker, t: &AnyObject, on: bool, tag: isize, x: f64, y: f64) -> Retained<NSSwitch> {
    unsafe {
        let s = NSSwitch::new(mtm);
        s.setFrame(r(x, y, 38.0, 22.0));
        s.setState(on as isize);
        s.setTag(tag);
        s.setTarget(Some(t));
        s.setAction(Some(sel!(clicked:)));
        s
    }
}

fn small_button(mtm: MainThreadMarker, t: &AnyObject, title: &str, tag: isize, f: NSRect) -> Retained<NSButton> {
    unsafe {
        let b = NSButton::buttonWithTitle_target_action(&ns(title), Some(t), Some(sel!(clicked:)), mtm);
        b.setBezelStyle(NSBezelStyle::Rounded);
        b.setControlSize(NSControlSize::Small);
        b.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        b.setTag(tag);
        b.setFrame(f);
        b
    }
}

fn chevron(mtm: MainThreadMarker, t: &AnyObject, sym: &str, x: f64) -> Retained<NSButton> {
    unsafe {
        let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(sym), None);
        let b = NSButton::buttonWithImage_target_action(img.as_deref().unwrap_or(&NSImage::new()), Some(t), Some(sel!(clicked:)), mtm);
        b.setBordered(false);
        b.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        b.setFrame(r(x, (ROW - 22.0) / 2.0, 22.0, 22.0));
        b
    }
}

struct AppRow {
    id: AppId,
    view: Retained<NSView>,
    sw: Retained<NSSwitch>,
    up: Retained<NSButton>,
    down: Retained<NSButton>,
    access: Option<Retained<NSButton>>,
    remove: Option<Retained<NSButton>>,
}

fn app_status(id: AppId) -> &'static str {
    let native = crate::apps::installed_path(id).is_some();
    match id {
        AppId::Claude => if native { "App installed" } else { "Opens claude.ai" },
        AppId::ChatGpt => if native { "App installed" } else { "Opens chatgpt.com" },
        AppId::Perplexity => if native { "App installed" } else { "Opens perplexity.ai" },
        AppId::Sabine => if native { "App installed" } else { "Get it at getsabine.com" },
        AppId::Siri => "Types your question to Siri",
        AppId::Custom(_) => if native { "Installed" } else if id.url().is_some() { "Opens in your browser" } else { "From the App Store" },
        AppId::Music => "Apple Music & Spotify",
        AppId::Notifications => "Needs Full Disk Access",
        AppId::Calendar => "Needs Calendar access",
    }
}

pub struct SettingsWindow {
    window: Retained<NSPanel>,
    size: Retained<NSSlider>,
    size_val: Retained<NSTextField>,
    /// Layout pop-ups: width, tabs, rows, corners, speed, hover, leave.
    layout_pops: [Retained<NSPopUpButton>; 7],
    rows: Vec<AppRow>,
    /// Slot order of the app rows.
    order: std::cell::RefCell<Vec<AppId>>,
    checks: Vec<(&'static str, Retained<NSSwitch>)>,
    close_pops: Vec<(AppId, Retained<NSPopUpButton>)>,
    upd_status: Retained<NSTextField>,
    upd_install: Retained<NSButton>,
    /// Last values pushed by `set_update_status`, so views are only touched on change.
    upd_cache: std::cell::RefCell<(String, bool)>,
    scroll: Retained<NSScrollView>,
}

impl SettingsWindow {
    /// The underlying window (for ordering it on screen).
    pub fn window(&self) -> &NSWindow { &self.window }

    /// Rebuilds the contents in place (same window, same scroll position), e.g. after apps were
    /// switched on/off so the Closing card only lists the enabled ones.
    pub fn rebuild(&mut self, mtm: MainThreadMarker, target: &ActionTarget, s: &Settings) {
        unsafe {
            // remember how far down we were, measured from the top of the document
            let clip = self.scroll.contentView();
            let doc_h = self.scroll.documentView().map(|d| d.frame().size.height).unwrap_or(0.0);
            let from_top = doc_h - (clip.bounds().origin.y + clip.bounds().size.height);
            let fresh = SettingsWindow::new(mtm, target, s);
            let content = fresh.window.contentView();
            fresh.window.setContentView(None);
            self.window.setContentView(content.as_deref());
            let SettingsWindow { size, size_val, layout_pops, rows, order, checks, close_pops, upd_status, upd_install, scroll, .. } = fresh;
            let cache = self.upd_cache.borrow().clone();
            self.size = size; self.size_val = size_val; self.layout_pops = layout_pops; self.rows = rows; self.order = order; self.checks = checks;
            self.close_pops = close_pops; self.upd_status = upd_status; self.upd_install = upd_install; self.scroll = scroll;
            // push the last update status into the new views
            *self.upd_cache.borrow_mut() = (String::new(), false);
            self.set_update_status(&cache.0, cache.1);
            let clip = self.scroll.contentView();
            let new_h = self.scroll.documentView().map(|d| d.frame().size.height).unwrap_or(0.0);
            let y = (new_h - from_top - clip.bounds().size.height).max(0.0);
            clip.scrollToPoint(NSPoint::new(0.0, y));
            self.scroll.reflectScrolledClipView(&clip);
        }
    }

    pub fn new(mtm: MainThreadMarker, target: &ActionTarget, s: &Settings) -> SettingsWindow {
        let t: &AnyObject = target;
        let act = Some(sel!(clicked:));
        // document layout, top-down (y measured from the top of the document)
        let napps = s.apps.len().max(1);
        let apps_y = 96.0; let apps_h = ROW * napps as f64;
        // Closing lists only the apps that are switched on, in the island's order (and disappears if none are)
        let closing: Vec<AppId> = s.apps.iter().filter(|a| a.1).map(|a| a.0).collect();
        let close_label_y = apps_y + apps_h + 40.0; let close_y = close_label_y + 20.0; let close_h = ROW * closing.len() as f64;
        let live_label_y = if closing.is_empty() { close_label_y } else { close_y + close_h + 40.0 }; let live_y = live_label_y + 20.0; let live_h = ROW * 2.0;
        let lay_label_y = live_y + live_h + 20.0; let lay_y = lay_label_y + 20.0; let lay_h = SLIDER_ROW + ROW * 8.0;
        let ask_label_y = lay_y + lay_h + 48.0; let ask_y = ask_label_y + 20.0; let ask_h = ROW * 4.0;
        let upd_label_y = ask_y + ask_h + 48.0; let upd_y = upd_label_y + 20.0; let upd_h = ROW;
        let dh = upd_y + upd_h + 28.0;
        unsafe {
            // Nonactivating panel: interacting with the island (which activates the app) never
            // raises or orders this window; it only comes forward when clicked directly.
            let window = unsafe { Retained::cast::<NSPanel>(NSPanel::initWithContentRect_styleMask_backing_defer(
                NSPanel::alloc(mtm), r(0.0, 0.0, W, H),
                NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable
                    | NSWindowStyleMask::Resizable | NSWindowStyleMask::FullSizeContentView | NSWindowStyleMask::NonactivatingPanel,
                NSBackingStoreType::Buffered, false)) };
            window.setTitle(&ns("Dynamic Island"));
            window.setTitlebarAppearsTransparent(true);
            window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
            window.setReleasedWhenClosed(false);
            window.center();

            let fx = NSVisualEffectView::new(mtm);
            fx.setMaterial(NSVisualEffectMaterial::WindowBackground);
            fx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            fx.setState(NSVisualEffectState::Active);
            fx.setFrame(r(0.0, 0.0, W, H));
            window.setContentView(Some(&fx));

            let doc = NSView::initWithFrame(NSView::alloc(mtm), r(0.0, 0.0, W, dh));
            let top = |y: f64, h: f64| dh - y - h;

            doc.addSubview(&label(mtm, "Your island", 24.0, true, false, r(M, top(10.0, 30.0), CW, 30.0)));
            doc.addSubview(&label(mtm, "Pick the apps that live in the notch, and the order they appear in.", 12.0, false, true, r(M, top(44.0, 18.0), CW, 18.0)));
            let section = |text: &str, y: f64| label(mtm, &text.to_uppercase(), 11.0, true, true, r(M + 4.0, top(y, 14.0), CW, 14.0));

            // ---- apps card ----
            doc.addSubview(&section("Apps in your island", apps_y - 20.0));
            let apps_card = card(mtm, apps_y, apps_h, dh);
            let acv = apps_card.contentView().unwrap();
            for i in 1..napps { acv.addSubview(&hairline(mtm, 16.0, apps_h - ROW * i as f64, CW - 32.0)); }
            let mut rows = Vec::new();
            for (id, on) in &s.apps {
                let v = NSView::initWithFrame(NSView::alloc(mtm), r(0.0, 0.0, CW, ROW));
                let ic = match crate::apps::icon(*id) {
                    Some(i) => NSImageView::imageViewWithImage(&i, mtm),
                    None => {
                        let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(id.symbol()), None);
                        let iv = NSImageView::imageViewWithImage(img.as_deref().unwrap_or(&NSImage::new()), mtm);
                        let (cr, cg, cb) = id.accent();
                        iv.setContentTintColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(cr, cg, cb, 1.0)));
                        iv
                    }
                };
                ic.setFrame(r(16.0, (ROW - 28.0) / 2.0, 28.0, 28.0));
                v.addSubview(&ic);
                v.addSubview(&label(mtm, id.title(), 13.0, false, false, r(58.0, 26.0, 180.0, 17.0)));
                v.addSubview(&label(mtm, app_status(*id), 11.0, false, true, r(58.0, 9.0, 180.0, 15.0)));
                let sw = switch(mtm, t, *on, 0, CW - 16.0 - 38.0, (ROW - 22.0) / 2.0);
                let down = chevron(mtm, t, "chevron.down", CW - 16.0 - 38.0 - 10.0 - 22.0);
                let up = chevron(mtm, t, "chevron.up", CW - 16.0 - 38.0 - 10.0 - 22.0 - 22.0);
                let access = match id {
                    AppId::Notifications | AppId::Calendar => {
                        let tag = if *id == AppId::Notifications { TAG_NOTIF_ACCESS } else { TAG_CAL_ACCESS };
                        let b = small_button(mtm, t, "Grant Access…", tag, r(CW - 16.0 - 38.0 - 10.0 - 44.0 - 10.0 - 104.0, (ROW - 22.0) / 2.0, 104.0, 22.0));
                        v.addSubview(&b);
                        Some(b)
                    }
                    _ => None,
                };
                let remove = if id.removable() {
                    let b = chevron(mtm, t, "minus.circle", CW - 16.0 - 38.0 - 10.0 - 22.0 - 22.0 - 12.0 - 22.0);
                    b.setToolTip(Some(&ns("Remove from the island")));
                    v.addSubview(&b);
                    Some(b)
                } else { None };
                v.addSubview(&up); v.addSubview(&down); v.addSubview(&sw);
                acv.addSubview(&v);
                rows.push(AppRow { id: *id, view: v, sw, up, down, access, remove });
            }
            doc.addSubview(&apps_card);
            doc.addSubview(&label(mtm, "Use the arrows to reorder. The first enabled app opens by default.", 11.0, false, true, r(M + 4.0, top(apps_y + apps_h + 8.0, 14.0), CW - 120.0, 14.0)));
            doc.addSubview(&small_button(mtm, t, "Add Apps…", TAG_ADD_APPS, r(M + CW - 104.0, top(apps_y + apps_h + 5.0, 22.0), 104.0, 22.0)));

            // generic switch row: title + subtitle + switch
            let opt_row = |parent: &NSView, ch: f64, slot: usize, title: &str, sub: &str, on: bool| -> Retained<NSSwitch> {
                let y0 = ch - ROW * (slot as f64 + 1.0);
                parent.addSubview(&label(mtm, title, 13.0, false, false, r(16.0, y0 + 26.0, CW - 90.0, 17.0)));
                parent.addSubview(&label(mtm, sub, 11.0, false, true, r(16.0, y0 + 9.0, CW - 90.0, 15.0)));
                let sw = switch(mtm, t, on, TAG_OPT, CW - 16.0 - 38.0, y0 + (ROW - 22.0) / 2.0);
                parent.addSubview(&sw);
                sw
            };
            let mut checks: Vec<(&'static str, Retained<NSSwitch>)> = Vec::new();

            // ---- closing card ----
            let mut close_pops = Vec::new();
            if !closing.is_empty() {
            doc.addSubview(&section("Closing", close_label_y));
            let closec = card(mtm, close_y, close_h, dh);
            let ccv = closec.contentView().unwrap();
            for i in 1..closing.len() { ccv.addSubview(&hairline(mtm, 16.0, close_h - ROW * i as f64, CW - 32.0)); }
            for (i, id) in closing.iter().enumerate() {
                let y0 = close_h - ROW * (i as f64 + 1.0);
                let ic = match crate::apps::icon(*id) {
                    Some(im) => NSImageView::imageViewWithImage(&im, mtm),
                    None => {
                        let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(id.symbol()), None);
                        let iv = NSImageView::imageViewWithImage(img.as_deref().unwrap_or(&NSImage::new()), mtm);
                        let (cr, cg, cb) = id.accent();
                        iv.setContentTintColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(cr, cg, cb, 1.0)));
                        iv
                    }
                };
                ic.setFrame(r(16.0, y0 + (ROW - 28.0) / 2.0, 28.0, 28.0));
                ccv.addSubview(&ic);
                ccv.addSubview(&label(mtm, id.title(), 13.0, false, false, r(58.0, y0 + (ROW - 17.0) / 2.0, 180.0, 17.0)));
                let pw = 170.0;
                let pop = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), r(CW - 16.0 - pw, y0 + (ROW - 22.0) / 2.0, pw, 22.0), false);
                pop.setControlSize(NSControlSize::Small);
                pop.setFont(Some(&NSFont::systemFontOfSize(11.0)));
                pop.addItemWithTitle(&ns("When I move away"));
                pop.addItemWithTitle(&ns("When I click elsewhere"));
                pop.selectItemAtIndex(if s.close_mode(*id) == CloseMode::ClickAway { 1 } else { 0 });
                pop.setTag(TAG_CLOSE_BASE + s.apps.iter().position(|a| a.0 == *id).unwrap_or(0) as isize);
                pop.setTarget(Some(t));
                pop.setAction(act);
                ccv.addSubview(&pop);
                close_pops.push((*id, pop));
            }
            doc.addSubview(&closec);
            doc.addSubview(&label(mtm, "What keeps each app open after you click in it.", 11.0, false, true, r(M + 4.0, top(close_y + close_h + 8.0, 14.0), CW, 14.0)));
            }

            // ---- live card ----
            doc.addSubview(&section("In the notch", live_label_y));
            let live = card(mtm, live_y, live_h, dh);
            let lcv = live.contentView().unwrap();
            lcv.addSubview(&hairline(mtm, 16.0, live_h - ROW, CW - 32.0));
            checks.push(("music_live", opt_row(&lcv, live_h, 0, "Now Playing in the notch", "Album art and bars beside the notch while music plays", s.music_live)));
            checks.push(("notif_banners", opt_row(&lcv, live_h, 1, "Notification banners", "New notifications drop down from the notch", s.notif_banners)));
            doc.addSubview(&live);

            // ---- layout card: size slider on top, then seven pop-ups ----
            doc.addSubview(&section("Layout", lay_label_y));
            let lay = card(mtm, lay_y, lay_h, dh);
            let ycv = lay.contentView().unwrap();
            for i in 0..8 { ycv.addSubview(&hairline(mtm, 16.0, ROW * (i as f64 + 1.0), CW - 32.0)); }
            let sy = lay_h - SLIDER_ROW;
            ycv.addSubview(&label(mtm, "Size", 13.0, false, false, r(16.0, sy + (SLIDER_ROW - 17.0) / 2.0, 90.0, 17.0)));
            let size = NSSlider::sliderWithValue_minValue_maxValue_target_action(s.expanded_scale, 0.7, 1.3, Some(t), act, mtm);
            size.setFrame(r(110.0, sy + (SLIDER_ROW - 24.0) / 2.0, CW - 110.0 - 70.0, 24.0));
            size.setTag(1); size.setContinuous(true);
            ycv.addSubview(&size);
            let size_val = label(mtm, "", 11.0, false, true, r(CW - 16.0 - 44.0, sy + (SLIDER_ROW - 15.0) / 2.0, 44.0, 15.0));
            size_val.setAlignment(NSTextAlignment::Right);
            ycv.addSubview(&size_val);
            let lp = s.layout;
            let rows_sel = LayoutPrefs::ROWS.iter().position(|r| r.1 == lp.rows).unwrap_or(1);
            let specs: [(&str, &str, Vec<&str>, usize); 7] = [
                ("Width", "How wide the open island is", LayoutPrefs::WIDTHS.iter().map(|w| w.0).collect(), lp.width as usize),
                ("Tabs", "Where the app icons sit", LayoutPrefs::TABS.to_vec(), lp.tabs as usize),
                ("List length", "Rows in notifications, calendar and app lists", LayoutPrefs::ROWS.iter().map(|r| r.0).collect(), rows_sel),
                ("Corners", "Shape of the open island", LayoutPrefs::CORNERS.iter().map(|c| c.0).collect(), lp.corners as usize),
                ("Animation speed", "How soon it reacts, and how fast it moves", LayoutPrefs::SPEEDS.iter().map(|c| c.0).collect(), lp.speed as usize),
                ("Open sensitivity", "How far into the notch before it opens", LayoutPrefs::HOVERS.to_vec(), lp.hover as usize),
                ("Close sensitivity", "How far away before it closes", LayoutPrefs::LEAVES.iter().map(|c| c.0).collect(), lp.leave as usize),
            ];
            let mut pops: Vec<Retained<NSPopUpButton>> = Vec::new();
            for (i, (title, sub, items, sel)) in specs.into_iter().enumerate() {
                let y0 = lay_h - SLIDER_ROW - ROW * (i as f64 + 1.0);
                ycv.addSubview(&label(mtm, title, 13.0, false, false, r(16.0, y0 + 26.0, 200.0, 17.0)));
                ycv.addSubview(&label(mtm, sub, 11.0, false, true, r(16.0, y0 + 9.0, 280.0, 15.0)));
                let pw = 170.0;
                let pop = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), r(CW - 16.0 - pw, y0 + (ROW - 22.0) / 2.0, pw, 22.0), false);
                pop.setControlSize(NSControlSize::Small);
                pop.setFont(Some(&NSFont::systemFontOfSize(11.0)));
                for it in items { pop.addItemWithTitle(&ns(it)); }
                pop.selectItemAtIndex(sel as isize);
                pop.setTag(TAG_LAYOUT);
                pop.setTarget(Some(t));
                pop.setAction(act);
                ycv.addSubview(&pop);
                pops.push(pop);
            }
            let layout_pops: [Retained<NSPopUpButton>; 7] = pops.try_into().ok().unwrap();
            // last row: back to the standard layout (100%, regular width, automatic tabs, standard lists, round)
            ycv.addSubview(&label(mtm, "Restore defaults", 13.0, false, false, r(16.0, 26.0, 200.0, 17.0)));
            ycv.addSubview(&label(mtm, "90% size, regular width, standard lists and hover, round corners", 11.0, false, true, r(16.0, 9.0, 300.0, 15.0)));
            ycv.addSubview(&small_button(mtm, t, "Restore Defaults", TAG_LAYOUT_RESET, r(CW - 16.0 - 124.0, (ROW - 22.0) / 2.0, 124.0, 22.0)));
            doc.addSubview(&lay);
            doc.addSubview(&label(mtm, "The island opens while you change these, so you can see them.", 11.0, false, true, r(M + 4.0, top(lay_y + lay_h + 8.0, 14.0), CW, 14.0)));

            // ---- ask options card ----
            doc.addSubview(&section("Ask bar", ask_label_y));
            let ask = card(mtm, ask_y, ask_h, dh);
            let kcv = ask.contentView().unwrap();
            for i in 1..4 { kcv.addSubview(&hairline(mtm, 16.0, ask_h - ROW * i as f64, CW - 32.0)); }
            checks.push(("auto_send", opt_row(&kcv, ask_h, 0, "Send automatically", "Otherwise just fill in the message", s.auto_send)));
            checks.push(("smart_screen", opt_row(&kcv, ask_h, 1, "Smart screenshots", "Only attach your screen when the question needs it", s.smart_screen)));
            checks.push(("haptics", opt_row(&kcv, ask_h, 2, "Haptics", "A trackpad tap when something finishes", s.haptics)));
            checks.push(("login", opt_row(&kcv, ask_h, 3, "Start at login", "Launch Dynamic Island when you log in", s.login)));
            doc.addSubview(&ask);
            doc.addSubview(&label(mtm, "Screenshots need Screen Recording; pasting and sending need Accessibility. macOS asks the first time.", 11.0, false, true, r(M + 4.0, top(ask_y + ask_h + 8.0, 28.0), CW - 8.0, 28.0)));

            // ---- updates card ----
            doc.addSubview(&section("Updates", upd_label_y));
            let upd = card(mtm, upd_y, upd_h, dh);
            let ucv = upd.contentView().unwrap();
            ucv.addSubview(&label(mtm, "Software update", 13.0, false, false, r(16.0, 26.0, 200.0, 17.0)));
            let initial = format!("Notch Island {}", crate::updater::Updater::current_version());
            let upd_status = label(mtm, &initial, 11.0, false, true, r(16.0, 9.0, 230.0, 15.0));
            ucv.addSubview(&upd_status);
            let upd_install = small_button(mtm, t, "Install Update", TAG_INSTALL_UPDATE, r(CW - 16.0 - 96.0, (ROW - 22.0) / 2.0, 96.0, 22.0));
            upd_install.setHidden(true);
            let upd_check = small_button(mtm, t, "Check for Updates", TAG_CHECK_UPDATES, r(CW - 16.0 - 96.0 - 8.0 - 124.0, (ROW - 22.0) / 2.0, 124.0, 22.0));
            ucv.addSubview(&upd_install); ucv.addSubview(&upd_check);
            doc.addSubview(&upd);

            // ---- scroll view + bottom bar ----
            let sv = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), r(0.0, BAR, W, H - BAR - 28.0));
            sv.setDrawsBackground(false);
            sv.setHasVerticalScroller(true);
            sv.setAutohidesScrollers(true);
            sv.setBorderType(NSBorderType::NoBorder);
            sv.setDocumentView(Some(&doc));
            fx.addSubview(&sv);
            doc.scrollPoint(NSPoint::new(0.0, dh));
            fx.addSubview(&hairline(mtm, 0.0, BAR, W));
            let q = NSButton::buttonWithTitle_target_action(&ns("Quit"), Some(t), act, mtm);
            q.setTag(TAG_QUIT); q.setFrame(r(W - M - 100.0 - 10.0 - 110.0, 16.0, 100.0, 28.0));
            let un = NSButton::buttonWithTitle_target_action(&ns("Uninstall…"), Some(t), act, mtm);
            un.setTag(TAG_UNINSTALL); un.setFrame(r(W - M - 110.0, 16.0, 110.0, 28.0));
            un.setBezelColor(Some(&NSColor::systemRedColor()));
            fx.addSubview(&q); fx.addSubview(&un);

            let order = std::cell::RefCell::new(s.apps.iter().map(|a| a.0).collect::<Vec<_>>());
            let w = SettingsWindow { window, size, size_val, layout_pops, rows, order, checks, close_pops, upd_status, upd_install, upd_cache: std::cell::RefCell::new((initial, false)), scroll: sv };
            w.layout();
            w.update_labels(s);
            w
        }
    }

    /// Positions each row in its slot and refreshes the slot-based tags. Only touches what changed.
    fn layout(&self) {
        let order = self.order.borrow();
        let n = order.len();
        unsafe {
            for (slot, id) in order.iter().enumerate() {
                let Some(row) = self.rows.iter().find(|x| x.id == *id) else { continue };
                let y = ROW * (n - 1 - slot) as f64;
                if row.view.frame().origin.y != y { row.view.setFrameOrigin(NSPoint::new(0.0, y)); }
                row.sw.setTag(TAG_APP_TOGGLE_BASE + slot as isize);
                row.up.setTag(TAG_APP_UP_BASE + slot as isize);
                row.down.setTag(TAG_APP_DOWN_BASE + slot as isize);
                if let Some(b) = &row.remove { b.setTag(TAG_APP_REMOVE_BASE + slot as isize); }
                if row.up.isEnabled() != (slot > 0) { row.up.setEnabled(slot > 0); }
                if row.down.isEnabled() != (slot + 1 < n) { row.down.setEnabled(slot + 1 < n); }
            }
        }
        drop(order);
        self.refresh_access();
    }

    /// "Grant Access…" shows only while its app is on.
    fn refresh_access(&self) {
        unsafe {
            for row in &self.rows {
                if let Some(b) = &row.access {
                    let hide = row.sw.state() != 1;
                    if b.isHidden() != hide { b.setHidden(hide); }
                }
            }
        }
    }

    pub fn show(&self, mtm: MainThreadMarker) {
        unsafe {
            let app = NSApplication::sharedApplication(mtm);
            app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
            self.window.makeKeyAndOrderFront(None);
            app.activateIgnoringOtherApps(true);
        }
    }

    pub fn is_visible(&self) -> bool { unsafe { self.window.isVisible() } }

    /// True when the settings window is the key (focused) window — i.e. the user clicked it.
    pub fn is_key(&self) -> bool { unsafe { self.window.isKeyWindow() } }

    fn apps_state(&self) -> Vec<(AppId, bool)> {
        let order = self.order.borrow();
        order.iter().filter_map(|id| self.rows.iter().find(|r| r.id == *id)).map(|r| (r.id, unsafe { r.sw.state() } == 1)).collect()
    }

    /// Handles reorder and toggle tags (mutating `s`, refreshing the rows). Returns true if it did.
    /// Call it before `read`.
    pub fn apply_action(&self, tag: isize, s: &mut Settings) -> bool {
        let n = self.order.borrow().len() as isize;
        let (base, off) = (tag - tag.rem_euclid(100), tag.rem_euclid(100));
        if !(0..n).contains(&off) || ![TAG_APP_TOGGLE_BASE, TAG_APP_UP_BASE, TAG_APP_DOWN_BASE, TAG_APP_REMOVE_BASE].contains(&base) { return false; }
        let i = off as usize;
        if base == TAG_APP_REMOVE_BASE {
            let id = self.order.borrow()[i];
            if !id.removable() { return true; }
            self.order.borrow_mut().remove(i);
            s.sticky.retain(|x| *x != id);
            s.apps = self.apps_state();
            return true;
        }
        match base {
            TAG_APP_UP_BASE if i > 0 => self.order.borrow_mut().swap(i, i - 1),
            TAG_APP_DOWN_BASE if (i as isize) + 1 < n => self.order.borrow_mut().swap(i, i + 1),
            _ => {}
        }
        self.layout();
        s.apps = self.apps_state();
        true
    }

    pub fn read(&self, old: &Settings) -> Settings {
        unsafe {
            let mut s = old.clone();
            s.expanded_scale = (self.size.doubleValue() * 100.0).round() / 100.0;
            let sel = |i: usize| self.layout_pops[i].indexOfSelectedItem().max(0) as usize;
            s.layout = LayoutPrefs { width: sel(0).min(3) as u8, tabs: sel(1).min(3) as u8,
                rows: LayoutPrefs::ROWS[sel(2).min(3)].1, corners: sel(3).min(2) as u8, speed: sel(4).min(3) as u8, hover: sel(5).min(3) as u8, leave: sel(6).min(3) as u8 };
            s.apps = self.apps_state();
            for (k, b) in &self.checks {
                let on = b.state() == 1;
                match *k {
                    "auto_send" => s.auto_send = on, "smart_screen" => s.smart_screen = on, "haptics" => s.haptics = on,
                    "login" => s.login = on, "music_live" => s.music_live = on, "notif_banners" => s.notif_banners = on, _ => {}
                }
            }
            let order = self.order.borrow();
            for (id, p) in self.close_pops.iter().filter(|(id, _)| order.contains(id)) {
                s.set_close_mode(*id, if p.indexOfSelectedItem() == 1 { CloseMode::ClickAway } else { CloseMode::Leave });
            }
            self.refresh_access();
            s
        }
    }

    /// Updater state -> Settings card. Only touches views when something changed.
    pub fn set_update_status(&self, line: &str, can_install: bool) {
        let mut c = self.upd_cache.borrow_mut();
        unsafe {
            if c.0 != line { self.upd_status.setStringValue(&ns(line)); c.0 = line.to_string(); }
            if c.1 != can_install { self.upd_install.setHidden(!can_install); c.1 = can_install; }
        }
    }

    /// Puts these values into the Layout controls (after Restore Defaults; `read` then picks them up).
    pub fn show_layout(&self, s: &Settings) {
        unsafe {
            self.size.setDoubleValue(s.expanded_scale);
            let l = s.layout;
            self.layout_pops[0].selectItemAtIndex(l.width as isize);
            self.layout_pops[1].selectItemAtIndex(l.tabs as isize);
            self.layout_pops[2].selectItemAtIndex(LayoutPrefs::ROWS.iter().position(|r| r.1 == l.rows).unwrap_or(1) as isize);
            self.layout_pops[3].selectItemAtIndex(l.corners as isize);
            self.layout_pops[4].selectItemAtIndex(l.speed as isize);
            self.layout_pops[5].selectItemAtIndex(l.hover as isize);
            self.layout_pops[6].selectItemAtIndex(l.leave as isize);
        }
    }

    pub fn update_labels(&self, s: &Settings) {
        unsafe { self.size_val.setStringValue(&ns(&format!("{:.0}%", s.expanded_scale * 100.0))); }
    }
}

// ---------------------------------------------------------------------------
// Claude Code hooks (~/.claude/settings.json). Only touches entries it added.
// ---------------------------------------------------------------------------

const EVENTS: [&str; 6] = ["UserPromptSubmit", "PreToolUse", "PostToolUse", "Notification", "Stop", "SessionEnd"];

fn claude_settings_path() -> PathBuf { home().join(".claude/settings.json") }

fn is_ours(entry: &Value) -> bool {
    entry["hooks"].as_array().map(|hs| hs.iter().any(|h| {
        h["command"].as_str().map(|c| c.contains("notch-island") && c.trim_end().ends_with(" hook")).unwrap_or(false)
    })).unwrap_or(false)
}

fn strip_ours(v: &mut Value) {
    if let Some(hooks) = v.get_mut("hooks").and_then(|h| h.as_object_mut()) {
        for ev in EVENTS {
            if let Some(arr) = hooks.get_mut(ev).and_then(|a| a.as_array_mut()) {
                arr.retain(|e| !is_ours(e));
            }
            if hooks.get(ev).and_then(|a| a.as_array()).map(|a| a.is_empty()).unwrap_or(false) { hooks.remove(ev); }
        }
        if hooks.is_empty() { v.as_object_mut().unwrap().remove("hooks"); }
    }
}

fn read_claude_settings() -> Result<Value, String> {
    let p = claude_settings_path();
    match std::fs::read_to_string(&p) {
        Ok(t) if !t.trim().is_empty() => serde_json::from_str(&t).map_err(|e| format!("couldn't parse {}: {e}", p.display())),
        _ => Ok(json!({})),
    }
}

fn write_claude_settings(v: &Value) -> Result<(), String> {
    let p = claude_settings_path();
    let backup = home().join(".claude/settings.json.before-dynamic-island");
    if p.exists() && !backup.exists() { let _ = std::fs::copy(&p, &backup); }
    let _ = std::fs::create_dir_all(home().join(".claude"));
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(v).unwrap() + "\n").map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

pub fn install_claude_hooks() -> Result<(), String> {
    let mut v = read_claude_settings()?;
    strip_ours(&mut v);
    let cmd = format!("\"{}\" hook", exe());
    let obj = v.as_object_mut().ok_or("settings.json isn't an object")?;
    let hooks = obj.entry("hooks").or_insert(json!({})).as_object_mut().ok_or("hooks isn't an object")?;
    for ev in EVENTS {
        let arr = hooks.entry(ev).or_insert(json!([])).as_array_mut().ok_or("bad hooks array")?;
        let mut entry = json!({ "hooks": [ { "type": "command", "command": cmd, "timeout": 5 } ] });
        if ev == "PreToolUse" || ev == "PostToolUse" { entry["matcher"] = json!("*"); }
        arr.push(entry);
    }
    write_claude_settings(&v)
}

pub fn remove_claude_hooks() -> Result<(), String> {
    let mut v = read_claude_settings()?;
    strip_ours(&mut v);
    write_claude_settings(&v)
}

// ---------------------------------------------------------------------------
// Login item (LaunchAgent)
// ---------------------------------------------------------------------------

pub fn set_login_item(on: bool) {
    let p = agent_path();
    if on {
        let plist = format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key><array><string>{}</string><string>--background</string></array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
</dict>
</plist>
"#, exe());
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(&p, plist);
    } else {
        let uid = unsafe { libc::getuid() };
        // bootout can take a moment: keep it off the main thread.
        std::thread::spawn(move || {
            let _ = std::process::Command::new("launchctl").args(["bootout", &format!("gui/{uid}/{LABEL}")]).output();
        });
        let _ = std::fs::remove_file(&p);
    }
}

// ---------------------------------------------------------------------------
// Uninstall
// ---------------------------------------------------------------------------

pub fn confirm_uninstall(mtm: MainThreadMarker) -> bool {
    unsafe {
        let a = NSAlert::new(mtm);
        a.setMessageText(&ns("Uninstall Dynamic Island?"));
        a.setInformativeText(&ns("This removes the app, its settings, its chat history folder and the login item. Claude Code and the Claude app are left alone."));
        a.setAlertStyle(NSAlertStyle::Warning);
        a.addButtonWithTitle(&ns("Uninstall"));
        a.addButtonWithTitle(&ns("Cancel"));
        a.runModal() == 1000
    }
}

pub fn cleanup_socket() { let _ = std::fs::remove_file(crate::SOCK); }

pub fn uninstall() {
    let _ = remove_claude_hooks();
    set_login_item(false);
    let _ = std::fs::remove_dir_all(support_dir());
    cleanup_socket();
    // remove the app bundle we're running from (only if it really is ours)
    if let Ok(p) = std::env::current_exe() {
        if let Some(app) = p.ancestors().find(|a| a.extension().map(|e| e == "app").unwrap_or(false)) {
            if app.file_name().map(|n| n == "Dynamic Island.app").unwrap_or(false) {
                let _ = std::fs::remove_dir_all(app);
            }
        }
    }
}
