#![allow(unused_unsafe, deprecated, non_snake_case, non_upper_case_globals, dead_code, clippy::all)]
//! Notch Island: the apps you pick, living in your MacBook's notch.
//!
//! Hover or click the notch. Switch between the apps you chose in Settings (Claude, ChatGPT,
//! Perplexity, Now Playing, Notifications, Calendar). While closed, the notch shows live
//! activities: what's playing, a new notification, an event about to start, a message being sent.
//!
//!   notch-island               -> start (or open Settings if already running)
//!   notch-island --background  -> start without opening Settings (login item)

mod apps;
mod ask;
mod calendar;
mod catalog;
mod chat;
mod library;
mod media;
mod notifs;
mod pacer;
mod packs;
mod ring;
mod settings;
mod updater;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_quartz_core::{CABasicAnimation, CAMediaTiming, CAMediaTimingFunction};

use apps::AppId;
use chat::ChatEv;
use pacer::Wants;
use settings::Settings;

pub const SOCK: &str = "/tmp/notch-island.sock";

// ============================================================================
// Single instance + "open settings" messages
// ============================================================================

/// Wakes the island's frame loop from AppKit callbacks (e.g. the library's Add button).
pub fn wake_now() { PACER.with(|p| if let Some(h) = p.borrow().as_ref() { h.wake_now(); }); }

fn send(msg: &serde_json::Value) -> bool {
    match UnixStream::connect(SOCK) {
        Ok(mut s) => { let _ = s.set_write_timeout(Some(Duration::from_millis(300))); writeln!(s, "{}", msg).is_ok() }
        Err(_) => false,
    }
}

fn spawn_socket(listener: UnixListener, tx: Sender<()>, waker: pacer::Waker) {
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            let waker = waker.clone();
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                for line in BufReader::new(stream).lines().flatten() {
                    if line.contains("\"settings\"") { let _ = tx.send(()); waker.wake(); }
                }
            });
        }
    });
}

// ============================================================================
// Trackpad haptics (private MultitouchSupport actuator)
// ============================================================================

extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFArrayGetCount(a: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(a: *const c_void, i: isize) -> *const c_void;
}

type ActuateFn = unsafe extern "C" fn(*const c_void, i32, u32, f32, f32) -> i32;
struct Haptics { act: *const c_void, fire: ActuateFn }

fn haptics_init() -> Option<Haptics> {
    unsafe {
        let h = dlopen(c"/System/Library/PrivateFrameworks/MultitouchSupport.framework/MultitouchSupport".as_ptr(), 2);
        if h.is_null() { return None; }
        let s = |n: &std::ffi::CStr| { let p = dlsym(h, n.as_ptr()); if p.is_null() { None } else { Some(p) } };
        let list: unsafe extern "C" fn() -> *const c_void = std::mem::transmute(s(c"MTDeviceCreateList")?);
        let get_id: unsafe extern "C" fn(*const c_void, *mut u64) -> i32 = std::mem::transmute(s(c"MTDeviceGetDeviceID")?);
        let create: unsafe extern "C" fn(u64) -> *const c_void = std::mem::transmute(s(c"MTActuatorCreateFromDeviceID")?);
        let open: unsafe extern "C" fn(*const c_void) -> i32 = std::mem::transmute(s(c"MTActuatorOpen")?);
        let fire: ActuateFn = std::mem::transmute(s(c"MTActuatorActuate")?);
        let arr = list();
        if arr.is_null() { return None; }
        for i in 0..CFArrayGetCount(arr) {
            let d = CFArrayGetValueAtIndex(arr, i);
            let mut id = 0u64;
            get_id(d, &mut id);
            let a = create(id);
            if !a.is_null() && open(a) == 0 { return Some(Haptics { act: a, fire }); }
        }
        None
    }
}

impl Haptics {
    fn tap(&self) { unsafe { (self.fire)(self.act, 3, 0, 0.0, 0.0); } }
}

// ============================================================================
// Settings window target (actions queued by tag)
// ============================================================================

thread_local! {
    static ACTIONS: RefCell<Vec<isize>> = RefCell::new(Vec::new());
    static PACER: RefCell<Option<pacer::Handle>> = RefCell::new(None);
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DIActionTarget"]
    struct ActionTarget;

    unsafe impl NSObjectProtocol for ActionTarget {}

    impl ActionTarget {
        #[unsafe(method(clicked:))]
        fn clicked(&self, sender: &NSControl) {
            let tag = unsafe { sender.tag() };
            ACTIONS.with(|a| a.borrow_mut().push(tag));
            PACER.with(|p| if let Some(h) = p.borrow().as_ref() { h.wake_now(); });
        }
    }
);

impl ActionTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> { unsafe { msg_send![Self::alloc(mtm), init] } }
}

// ============================================================================
// UI helpers
// ============================================================================

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect { NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)) }
fn px(v: f64) -> f64 { (v * 2.0).round() / 2.0 }
fn smooth(e0: f64, e1: f64, x: f64) -> f64 { let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }
fn srgb(c: (f64, f64, f64)) -> Retained<NSColor> { unsafe { NSColor::colorWithSRGBRed_green_blue_alpha(c.0, c.1, c.2, 1.0) } }
fn white(a: f64) -> Retained<NSColor> { unsafe { NSColor::colorWithWhite_alpha(1.0, a) } }
fn ns(s: &str) -> Retained<NSString> { NSString::from_str(s) }
fn in_rect(r: &NSRect, x: f64, y: f64) -> bool { x >= r.origin.x && x <= r.origin.x + r.size.width && y >= r.origin.y && y <= r.origin.y + r.size.height }
fn now_unix() -> f64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0) }
fn date(t: f64) -> Retained<NSDate> { unsafe { NSDate::dateWithTimeIntervalSince1970(t) } }

fn mmss(s: f64) -> String { let s = s.max(0.0) as u64; format!("{}:{:02}", s / 60, s % 60) }

fn ago(t: f64) -> String {
    let d = (now_unix() - t).max(0.0);
    if d < 60.0 { "now".into() } else if d < 3600.0 { format!("{}m", (d / 60.0) as u64) }
    else if d < 86400.0 { format!("{}h", (d / 3600.0) as u64) } else { format!("{}d", (d / 86400.0) as u64) }
}

struct Label { v: Retained<NSTextField>, text: String, size: f64, weight: f64, color_key: f64 }

impl Label {
    fn new(mtm: MainThreadMarker, size: f64, weight: f64, color: &NSColor) -> Label {
        unsafe {
            let v = NSTextField::labelWithString(&ns(""), mtm);
            v.setTextColor(Some(color));
            v.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            v.setHidden(true);
            let mut l = Label { v, text: String::new(), size: 0.0, weight, color_key: -1.0 };
            l.set_size(size);
            l
        }
    }
    fn set_size(&mut self, size: f64) {
        if (self.size - size).abs() < 0.01 { return; }
        self.size = size;
        unsafe { self.v.setFont(Some(&NSFont::systemFontOfSize_weight(size, self.weight))); }
    }
    fn set(&mut self, s: &str) {
        if self.text != s { self.text = s.to_string(); unsafe { self.v.setStringValue(&ns(s)); } }
    }
    /// Recolours only when `key` changes.
    fn tint(&mut self, key: f64, c: &NSColor) {
        if self.color_key != key { self.color_key = key; unsafe { self.v.setTextColor(Some(c)); } }
    }
    fn align(&self, a: NSTextAlignment) { unsafe { self.v.setAlignment(a); } }
}

/// Positions a view (top-left coordinates) only when something changed. alpha 0 hides it.
fn place(v: &NSView, x: f64, top: f64, w: f64, h: f64, win_h: f64, alpha: f64) {
    unsafe {
        let hidden = alpha <= 0.01;
        if v.isHidden() != hidden { v.setHidden(hidden); }
        if hidden { return; }
        let r = rect(px(x), px(win_h - top - h), px(w), px(h));
        let f = v.frame();
        if f.origin.x != r.origin.x || f.origin.y != r.origin.y || f.size.width != r.size.width || f.size.height != r.size.height {
            v.setFrame(r);
        }
        let a = (alpha * 100.0).round() / 100.0;
        if (v.alphaValue() - a).abs() > 0.004 { v.setAlphaValue(a); }
    }
}
fn hide(v: &NSView) { unsafe { if !v.isHidden() { v.setHidden(true); } } }

fn pill(mtm: MainThreadMarker, color: &NSColor, radius: f64) -> Retained<NSBox> {
    unsafe {
        let b = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.0, 0.0, 10.0, 10.0));
        b.setBoxType(NSBoxType::Custom);
        b.setTitlePosition(NSTitlePosition::NoTitle);
        b.setBorderWidth(0.0);
        b.setFillColor(color);
        b.setCornerRadius(radius);
        b.setContentViewMargins(NSSize::new(0.0, 0.0));
        b.setHidden(true);
        b
    }
}

fn image_view(mtm: MainThreadMarker) -> Retained<NSImageView> {
    unsafe {
        let iv = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(0.0, 0.0, 10.0, 10.0));
        iv.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        iv.setHidden(true);
        iv
    }
}

/// Image view clipped to rounded corners (album art).
fn rounded_image(mtm: MainThreadMarker, radius: f64) -> Retained<NSImageView> {
    let iv = image_view(mtm);
    unsafe {
        iv.setImageScaling(NSImageScaling::ScaleAxesIndependently);
        iv.setWantsLayer(true);
        if let Some(l) = iv.layer() { l.setCornerRadius(radius); l.setMasksToBounds(true); }
    }
    iv
}

fn symbol_view(mtm: MainThreadMarker, name: &str, tint: &NSColor) -> Retained<NSImageView> {
    let iv = image_view(mtm);
    set_symbol(&iv, name);
    unsafe { iv.setContentTintColor(Some(tint)); }
    iv
}

fn set_symbol(iv: &NSImageView, name: &str) {
    unsafe {
        if let Some(img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(name), None) { iv.setImage(Some(&img)); }
    }
}

/// The app's icon, or its SF Symbol in its accent colour when it isn't installed.
fn set_app_icon(iv: &NSImageView, t: AppId) {
    unsafe {
        match apps::icon(t) {
            Some(i) => { iv.setImage(Some(&i)); iv.setContentTintColor(None); }
            None => { set_symbol(iv, t.symbol()); iv.setContentTintColor(Some(&srgb(t.accent()))); }
        }
    }
}

/// A plain layer-backed bar (for the equalizer), coloured through its layer.
fn bar_view(mtm: MainThreadMarker) -> Retained<NSView> {
    unsafe {
        let v = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, 3.0, 10.0));
        v.setWantsLayer(true);
        if let Some(l) = v.layer() { l.setCornerRadius(1.5); }
        v.setHidden(true);
        v
    }
}

fn set_layer_color(v: &NSView, c: &NSColor) {
    unsafe { if let Some(l) = v.layer() { let cg = c.CGColor(); l.setBackgroundColor(Some(&cg)); } }
}

/// Bars bounce on the render server (Core Animation), so they cost no frames of ours.
fn start_bounce(v: &NSView, i: usize) {
    unsafe {
        let Some(l) = v.layer() else { return };
        let a = CABasicAnimation::animationWithKeyPath(Some(&ns("transform.scale.y")));
        let from = NSNumber::new_f64(0.25);
        let to = NSNumber::new_f64(1.0);
        let (f, t): (&AnyObject, &AnyObject) = (&from, &to);
        a.setFromValue(Some(f));
        a.setToValue(Some(t));
        a.setDuration([0.43, 0.31, 0.52, 0.37][i % 4]);
        a.setAutoreverses(true);
        a.setRepeatCount(f32::INFINITY);
        a.setTimeOffset([0.0, 0.17, 0.08, 0.26][i % 4]);
        a.setTimingFunction(Some(&CAMediaTimingFunction::functionWithName(objc2_quartz_core::kCAMediaTimingFunctionEaseInEaseOut)));
        l.addAnimation_forKey(&a, Some(&ns("bounce")));
    }
}
fn stop_bounce(v: &NSView) { unsafe { if let Some(l) = v.layer() { l.removeAllAnimations(); } } }

/// A vivid version of the artwork's average colour, for tinting the bars (once per track).
fn art_tint(img: &NSImage) -> (f64, f64, f64) {
    unsafe {
        let fallback = (1.0, 1.0, 1.0);
        let Some(tiff) = img.TIFFRepresentation() else { return fallback };
        let Some(rep) = NSBitmapImageRep::imageRepWithData(&tiff) else { return fallback };
        let (w, h) = (rep.pixelsWide(), rep.pixelsHigh());
        if w < 2 || h < 2 { return fallback; }
        let space = NSColorSpace::sRGBColorSpace();
        let (mut r, mut g, mut b, mut wsum) = (0.0, 0.0, 0.0, 0.0);
        for yi in 0..6 { for xi in 0..6 {
            let x = w * (2 * xi + 1) / 12;
            let y = h * (2 * yi + 1) / 12;
            let Some(c) = rep.colorAtX_y(x, y) else { continue };
            let Some(c) = c.colorUsingColorSpace(&space) else { continue };
            let wt = 0.15 + c.saturationComponent() * c.brightnessComponent();
            r += c.redComponent() * wt; g += c.greenComponent() * wt; b += c.blueComponent() * wt; wsum += wt;
        } }
        if wsum <= 0.0 { return fallback; }
        let avg = NSColor::colorWithSRGBRed_green_blue_alpha(r / wsum, g / wsum, b / wsum, 1.0);
        let (hh, ss, bb) = (avg.hueComponent(), avg.saturationComponent(), avg.brightnessComponent());
        if ss < 0.12 { return (0.92, 0.92, 0.92); }
        let v = NSColor::colorWithHue_saturation_brightness_alpha(hh, (ss * 1.25).min(0.85), bb.max(0.82), 1.0);
        let Some(v) = v.colorUsingColorSpace(&space) else { return fallback };
        (v.redComponent(), v.greenComponent(), v.blueComponent())
    }
}

/// A 2×2 copy of the artwork: scaled up with smoothing it reads as a soft blur of its colours.
/// Made once per track; the view then just shows a static image.
#[allow(deprecated)]
fn glow_image(img: &NSImage) -> Option<Retained<NSImage>> {
    unsafe {
        let small = NSImage::initWithSize(NSImage::alloc(), NSSize::new(2.0, 2.0));
        small.lockFocus();
        img.drawInRect_fromRect_operation_fraction(rect(0.0, 0.0, 2.0, 2.0), NSRect::ZERO, NSCompositingOperation::Copy, 1.0);
        small.unlockFocus();
        Some(small)
    }
}

/// "Song - Single", "Song - EP" or just "Song": the album adds nothing next to the title.
fn album_is_title(album: &str, title: &str) -> bool {
    let a = album.trim();
    if a.is_empty() { return true; }
    let base = a.trim_end_matches(" - Single").trim_end_matches(" - EP").trim();
    base.eq_ignore_ascii_case(title.trim())
}

/// Is an app with this bundle id installed?
fn has_app(bundle: &str) -> bool {
    unsafe { NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&ns(bundle)).is_some() }
}

#[derive(Clone, Copy)]
struct Spring { x: f64, v: f64 }

impl Spring {
    fn step(&mut self, target: f64, dt: f64, response: f64, damping: f64) {
        if (target - self.x).abs() < 0.15 && self.v.abs() < 3.0 { self.x = target; self.v = 0.0; return; }
        let k = (2.0 * std::f64::consts::PI / response).powi(2);
        let c = 4.0 * std::f64::consts::PI * damping / response;
        let h = dt / 4.0;
        for _ in 0..4 {
            let a = k * (target - self.x) - c * self.v;
            self.v += a * h;
            self.x += self.v * h;
        }
    }
    fn settled(&self) -> bool { self.v == 0.0 }
}

/// Exponential approach for fades; snaps when close so it settles.
fn approach(x: &mut f64, to: f64, k: f64) { *x += (to - *x) * k; if (*x - to).abs() < 0.003 { *x = to; } }

// ============================================================================
// The island
// ============================================================================

#[derive(PartialEq, Clone, Copy, Debug)]
enum Live { Send, Music, Calendar, Update }

#[derive(PartialEq, Clone, Copy, Debug)]
enum Layout { Idle, Compact(Live), Banner, Prompt, Open }

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit { Tab(AppId), Gear, Cam, Mic, Send, Field, Prev, PlayPause, Next, Seek, Art, Shuffle, Repeat, OpenPlayer(usize), Notif(usize), CRow(usize), CBtn(usize), Action, Cal(usize), Banner, Skip, Update, Badge }

struct ActionBtn { bg: Retained<NSBox>, label: Label }

/// What the text field does in a custom app's panel.
#[derive(Clone, PartialEq, Debug)]
enum FieldMode { None, Pack(String), Quick, Commands }
enum RowIcon { App, File(String), Symbol(String), Bundle(String) }
impl RowIcon {
    fn key(&self) -> String {
        match self { RowIcon::App => "app".into(), RowIcon::File(p) => format!("f:{p}"), RowIcon::Symbol(s) => format!("s:{s}"), RowIcon::Bundle(b) => format!("b:{b}") }
    }
}
enum RowAct { Note, OpenApp, Doc(String), Window(usize, String), Command(Vec<String>), Pack(String, packs::Fields) }
struct UiRow { title: String, sub: String, detail: String, icon: RowIcon, act: RowAct }
impl UiRow {
    fn note(t: &str) -> UiRow { UiRow { title: t.to_string(), sub: String::new(), detail: String::new(), icon: RowIcon::Symbol("info.circle".into()), act: RowAct::Note } }
}
enum BtnAct { Pack(String), Open, Press(Vec<String>), Shell(String, String) }
/// Everything a custom app's panel shows, rebuilt only when its inputs change.
struct CustomView { field: FieldMode, placeholder: String, status: String, rows: Vec<UiRow>, buttons: Vec<(String, BtnAct)> }
type CustomSig = (AppId, u64, String, u64, bool);

struct AskViews {
    icon: Retained<NSImageView>,
    field: Retained<NSTextField>,
    cam: Retained<NSImageView>,
    mic: Retained<NSImageView>,
    sendb: Retained<NSImageView>,
    hint: Label,
}

struct MusicViews {
    /// Soft wash of the artwork's colours behind the whole tab (a 6×6 copy of the art, scaled up).
    glow: Retained<NSImageView>,
    art_bg: Retained<NSBox>,
    shuffle: Retained<NSImageView>,
    repeat: Retained<NSImageView>,
    play_bg: Retained<NSBox>,
    /// Equalizer beside the title while playing (Core Animation bounce, no frames of ours).
    eq: Vec<Retained<NSView>>,
    /// "Open Music" / "Open Spotify" when nothing is playing.
    open_btns: Vec<ActionBtn>,
    art: Retained<NSImageView>,
    art_empty: Retained<NSImageView>,
    title: Label,
    artist: Label,
    prev: Retained<NSImageView>,
    play: Retained<NSImageView>,
    next: Retained<NSImageView>,
    track: Retained<NSBox>,
    fill: Retained<NSBox>,
    t_el: Label,
    t_rem: Label,
    src: Retained<NSImageView>,
}

struct NotifRow { icon: Retained<NSImageView>, head: Label, when: Label, title: Label, body: Label }
struct CalRow { bar: Retained<NSBox>, title: Label, sub: Label, when: Label }

struct CompactViews {
    icon: Retained<NSImageView>,
    art: Retained<NSImageView>,
    ring: Retained<ring::UsageRing>,
    done: Retained<NSImageView>,
    bars: Vec<Retained<NSView>>,
    text: Label,
    dot: Retained<NSBox>,
}

struct BannerViews { icon: Retained<NSImageView>, title: Label, body: Label, head: Label }

/// The "update available" prompt that drops from the notch, plus the ear badge in the panel.
struct UpdateViews {
    icon: Retained<NSImageView>,
    title: Label,
    sub: Label,
    skip_bg: Retained<NSBox>,
    skip: Label,
    go_bg: Retained<NSBox>,
    go: Label,
    badge: Retained<NSImageView>,
    badge_ring: Retained<ring::UsageRing>,
    /// the same arrow, in the closed notch's right wing when the prompt has tucked away
    tuck: Retained<NSImageView>,
}

const UPDATE_BLUE: (f64, f64, f64) = (0.22, 0.52, 1.0);

/// How far outside the open island the pointer may stray before it counts as leaving.
const HOVER_PAD: f64 = 12.0;
// Now Playing grid (points at 100%): everything aligns to the art's top/bottom edges and to two columns
const MUSIC_ART: f64 = 72.0;
const MUSIC_PAD_TOP: f64 = 6.0;
const MUSIC_PAD_BOTTOM: f64 = 18.0; // card padding (10) + the same 8 pt gap the card keeps from the sides
// view pools hold the most rows any list can show (Settings → Layout → List length)
const NOTIF_ROWS: usize = settings::LayoutPrefs::MAX_ROWS;
const CAL_ROWS: usize = settings::LayoutPrefs::MAX_ROWS;
const CROWS: usize = settings::LayoutPrefs::MAX_ROWS;
const BARS: usize = 4;

struct Island {
    mtm: MainThreadMarker,
    settings: Settings,
    haptics: Option<Haptics>,
    target: Retained<ActionTarget>,
    settings_rx: Receiver<()>,
    settings_win: Option<settings::SettingsWindow>,
    library: Option<library::LibraryWindow>,
    /// custom-app panel: header icon, last notification ids shown, whether the app is installed
    custom_icon: Retained<NSImageView>,
    custom_installed: bool,
    pk: packs::Packs,
    /// the custom tab the panel is currently open on (packs refresh once per opening)
    pk_active: Option<AppId>,
    field_was: bool,
    crows: Vec<NotifRow>,
    cbtns: Vec<ActionBtn>,
    cview: RefCell<Option<(CustomSig, Rc<CustomView>)>>,
    /// keyboard-highlighted row in a custom panel
    sel: Option<usize>,
    cph: String,
    cicon: Vec<String>,
    dock_shown: bool,
    pacer: pacer::Handle,

    media: media::Media,
    notifs: notifs::Notifs,
    cal: calendar::Calendar,

    panel: Retained<ask::KeyPanel>,
    shape: Retained<NSBox>,
    screen: NSRect,
    nw: f64,
    nh: f64,
    w: Spring, h: Spring, r: Spring, bump: Spring,
    layout: Layout,
    vis_open: f64,
    vis_compact: f64,
    vis_banner: f64,
    hits: Vec<(NSRect, Hit)>,
    hover_hit: Option<Hit>,
    last_tick: Instant,
    start: Instant,
    last_shape: (f64, f64, f64, f64),
    /// change caches: (cam attach, send ready, play state, compact badge, music source)
    cache: [i8; 5],

    tab: AppId,
    tab_in: f64,
    tab_x: Spring,
    tabs: Vec<(AppId, Retained<NSImageView>)>,
    tab_sel: Retained<NSBox>,
    hover_box: Retained<NSBox>,
    gear: Retained<NSImageView>,
    ring: Retained<ring::UsageRing>,
    enabled: Vec<AppId>,

    ask: AskViews,
    music: MusicViews,
    notif_rows: Vec<NotifRow>,
    cal_rows: Vec<CalRow>,
    empty: Label,
    empty_sub: Label,
    action: ActionBtn,
    compact: CompactViews,
    banner_v: BannerViews,
    icon_cache: HashMap<String, Option<Retained<NSImage>>>,

    art_version: u64,
    art_img: Option<Retained<NSImage>>,
    /// Artwork tint (sRGB) for active shuffle/repeat; key of the last mode/tint styling applied.
    music_tint: (f64, f64, f64),
    music_key: i64,
    mbars_on: bool,
    /// Which players can be opened from the empty Now Playing tab (Music, Spotify), checked once.
    players: Vec<(&'static str, &'static str)>,
    bars_on: bool,

    open: bool,
    pinned: bool,
    want_focus: bool,
    focus_since: Option<Instant>,
    /// Ask-bar history, oldest first: sent messages and unsent drafts (↑/↓ to recall).
    history: Vec<String>,
    /// While browsing history: (index shown, what was in the field before browsing).
    hist_pos: Option<(usize, String)>,
    hover_in: Option<Instant>,
    /// Just sent: the pointer is still on the notch, so hovering must not reopen until it leaves.
    hover_hold: bool,
    hover_out: Option<Instant>,
    key_code: Rc<Cell<u8>>,
    prev_app: Option<Retained<NSRunningApplication>>,
    /// Settings → Layout preview: the island is shown open (without taking focus) until then.
    preview_until: Option<Instant>,
    screen_override: Option<bool>,
    /// Last camera click, to ignore the second half of a double click.
    cam_at: Option<Instant>,

    send_target: AppId,
    pending_shot: Option<(Instant, String)>,
    shot_rx: Option<(Receiver<bool>, String, String, Instant)>,
    job: Option<ask::SendJob>,
    sent_at: Option<Instant>,
    notice: Option<(String, Instant)>,

    banner: Option<(notifs::Notif, Instant)>,
    cal_live: Option<calendar::Event>,

    updater: updater::Updater,
    upd: UpdateViews,
    vis_prompt: f64,
    /// when the prompt for the current version first showed; after a while it tucks into a small badge
    prompt_at: Option<Instant>,
    prompt_tucked: bool,
    save_at: Option<Instant>,

    chat_tx: Sender<(u64, ChatEv)>,
    chat_rx: Receiver<(u64, ChatEv)>,
    last_ping: Option<Instant>,
    ping_at: Option<Instant>,
    five: f64,
    week: f64,
    time_fmt: Retained<NSDateFormatter>,
    day_fmt: Retained<NSDateFormatter>,
}

impl Island {
    fn s(&self) -> f64 { self.settings.expanded_scale }
    fn wing(&self) -> f64 { self.nh + 8.0 }
    /// Open island width. With tabs forced left of the notch it widens until they all fit there
    /// (both sides equally, the island stays centred on the notch), up to the screen width.
    fn pw(&self) -> f64 {
        let w = self.settings.layout.base_width() * self.s();
        if self.settings.layout.tabs != settings::LayoutPrefs::TABS_LEFT || self.enabled.len() < 2 { return w; }
        let ear = self.enabled.len() as f64 * 30.0 * self.s() + 18.0 * self.s() + 10.0;
        w.max(self.nw + 2.0 * ear).min(self.screen.size.width - 16.0)
    }
    /// Rows notifications / events show (standard 3), and app lists (standard 4).
    fn list_rows(&self) -> usize { self.settings.layout.rows(3) }
    fn app_rows(&self) -> usize { self.settings.layout.rows(packs::MAX_ROWS) }
    fn tab_step(&self) -> f64 {
        let full = 30.0 * self.s();
        // the room they have: one ear (shrinks only if the screen itself is too narrow) or the whole row
        let room = if self.tabs_in_ear() { self.ear_room() } else { self.pw() - 36.0 * self.s() };
        full.min(room / self.enabled.len().max(1) as f64)
    }
    /// Width tabs can use in the "ear" left of the notch.
    fn ear_room(&self) -> f64 { (self.pw() - self.nw) / 2.0 - 18.0 * self.s() - 10.0 }
    /// Tabs sit in the left ear when asked to, or (automatic) when they fit; otherwise in a row below it.
    fn tabs_in_ear(&self) -> bool {
        match self.settings.layout.tabs {
            0 => self.enabled.len() as f64 * 30.0 * self.s() <= self.ear_room(),
            t => t == settings::LayoutPrefs::TABS_LEFT,
        }
    }
    fn show_tabs(&self) -> bool { self.enabled.len() > 1 && self.settings.layout.tabs != 2 }
    fn content_top(&self) -> f64 {
        let s = self.s();
        self.nh + 10.0 * s + if self.show_tabs() && !self.tabs_in_ear() { 36.0 * s } else { 0.0 }
    }

    fn content_h(&self) -> f64 {
        let s = self.s();
        if self.enabled.is_empty() { return 64.0 * s; }
        match self.tab {
            a if a.is_ai() => 30.0 * s + 6.0 * s + 15.0 * s + 14.0 * s,
            a if a.is_custom() => {
                let v = self.custom_view();
                let n = v.rows.len();
                40.0 * s + if v.field != FieldMode::None { 36.0 * s } else { 0.0 } + n as f64 * 38.0 * s + if n > 0 { 8.0 * s } else { 4.0 * s }
            }
            AppId::Music => MUSIC_PAD_TOP * s + MUSIC_ART * s + MUSIC_PAD_BOTTOM * s,
            AppId::Notifications => {
                if self.notifs.access() != notifs::Access::Ok { return 64.0 * s; }
                let n = self.notifs.recent().len().min(self.list_rows());
                if n == 0 { 64.0 * s } else { n as f64 * 50.0 * s + 8.0 * s }
            }
            AppId::Calendar => {
                if self.cal.access() != calendar::Access::Ok { return 64.0 * s; }
                let n = self.cal.upcoming().len().min(self.list_rows());
                if n == 0 { 64.0 * s } else { n as f64 * 42.0 * s + 10.0 * s }
            }
            _ => 64.0 * s,
        }
    }

    /// Recent notifications from the current custom app (needs the notifications backend to have access).
    fn custom_notifs(&self) -> Vec<notifs::Notif> {
        let Some(b) = self.tab.bundle() else { return Vec::new() };
        if self.notifs.access() != notifs::Access::Ok { return Vec::new(); }
        self.notifs.recent().iter().filter(|n| n.bundle.eq_ignore_ascii_case(b)).take(self.app_rows()).cloned().collect()
    }

    fn size_of(&self, l: Layout) -> (f64, f64, f64) {
        match l {
            Layout::Idle => (self.nw, self.nh, 9.0),
            Layout::Compact(_) => (self.nw + 2.0 * self.wing(), self.nh, self.nh / 2.0),
            Layout::Banner => ((420.0 * self.s()).min(self.pw()), self.nh + 62.0 * self.s(), 24.0 * self.s() * self.settings.layout.corner_k()),
            Layout::Prompt => ((440.0 * self.s()).min(self.pw()), self.nh + 60.0 * self.s(), 24.0 * self.s() * self.settings.layout.corner_k()),
            Layout::Open => (self.pw(), self.content_top() + self.content_h(), 30.0 * self.s() * self.settings.layout.corner_k()),
        }
    }

    fn frame_at(&self, w: f64, h: f64) -> NSRect {
        let s = self.screen;
        rect(px(s.origin.x + s.size.width / 2.0 - w / 2.0), px(s.origin.y + s.size.height - h), px(w), px(h))
    }

    fn tap(&self) { if self.settings.haptics { if let Some(h) = &self.haptics { h.tap(); } } }
    fn field_text(&self) -> String { unsafe { self.ask.field.stringValue().to_string() } }
    fn will_attach(&self) -> bool {
        if !self.tab.takes_images() { return false; }
        self.screen_override.unwrap_or_else(|| !self.settings.smart_screen || ask::wants_screen(&self.field_text()))
    }
    /// What the camera shows: like `will_attach`, but dark while the box is empty (Return alone still sends the screen).
    fn cam_lit(&self) -> bool {
        self.will_attach() && (self.screen_override.is_some() || !self.settings.smart_screen || !self.field_text().trim().is_empty())
    }

    fn icon_for_bundle(&mut self, bundle: &str) -> Option<Retained<NSImage>> {
        if let Some(i) = self.icon_cache.get(bundle) { return i.clone(); }
        let img = unsafe {
            let ws = NSWorkspace::sharedWorkspace();
            ws.URLForApplicationWithBundleIdentifier(&ns(bundle)).and_then(|u| u.path()).map(|p| ws.iconForFile(&p))
        };
        self.icon_cache.insert(bundle.to_string(), img.clone());
        img
    }

    // ---------------- apps / tabs ----------------
    fn refresh_enabled(&mut self) {
        self.enabled = self.settings.enabled();
        let en = self.enabled.clone();
        let has = |a| en.contains(&a);
        let (m, n, c) = (has(AppId::Music), has(AppId::Notifications), has(AppId::Calendar));
        self.media.set_enabled(m);
        // custom apps show their own notifications: the backend is push-driven (kqueue), so it costs nothing idle
        let any_custom = self.enabled.iter().any(|a| a.is_custom());
        self.notifs.set_enabled(n || any_custom);
        self.cal.set_enabled(c);
        {
            let all: Vec<&str> = self.settings.apps.iter().filter(|a| a.0.is_custom()).map(|a| a.0.key()).collect();
            let on: Vec<&str> = self.enabled.iter().filter(|a| a.is_custom()).map(|a| a.key()).collect();
            self.pk.sync_apps(&all, &on);
        }
        self.sync_tabs();
        if !self.enabled.contains(&self.tab) {
            if let Some(t) = self.enabled.first().copied() { self.set_tab(t, false); }
        }
        for (a, v) in &self.tabs { if !self.enabled.contains(a) { hide(v); } }
        if !has(AppId::Claude) { self.ping_at = None; }
    }

    /// Tab icons follow the apps list: create views for new apps, drop the ones that were removed.
    fn sync_tabs(&mut self) {
        let all: Vec<AppId> = self.settings.apps.iter().map(|a| a.0).collect();
        self.tabs.retain(|(a, v)| { let keep = all.contains(a); if !keep { unsafe { v.removeFromSuperview(); } } keep });
        let content = self.panel.contentView().unwrap();
        for a in all {
            if self.tabs.iter().any(|t| t.0 == a) { continue; }
            let iv = image_view(self.mtm);
            set_app_icon(&iv, a);
            unsafe { content.addSubview(&iv); }
            self.tabs.push((a, iv));
        }
    }

    fn set_tab(&mut self, t: AppId, animate: bool) {
        if self.tab == t && animate { return; }
        self.tab = t;
        self.tab_in = if animate { 0.0 } else { 1.0 };
        self.hover_hit = None;
        if t.is_custom() { set_app_icon(&self.custom_icon, t); self.custom_installed = apps::installed_path(t).is_some(); }
        self.cph.clear();
        if self.tab_field() {
            unsafe { self.ask.field.setPlaceholderString(Some(&ns(t.placeholder()))); }
            set_app_icon(&self.ask.icon, t);
            self.cache[0] = -1;
            self.cache[1] = -1;
            if self.open { self.want_focus = true; }
        } else if self.open {
            unsafe { let _ = self.panel.makeFirstResponder(None); }
        }
        // switching (by key or click) to an app that closes when you move away drops the pin
        if self.open && self.settings.close_mode(t) == settings::CloseMode::Leave { self.pinned = false; }
        if self.open && t == AppId::Calendar && self.cal.access() == calendar::Access::NotAsked { self.cal.request_access(); }
        if self.settings.last_app != t.key() { self.settings.last_app = t.key().into(); self.settings.save(); }
        if self.open && t == AppId::Claude { self.maybe_ping(); }
        if self.open && t == AppId::Music { self.media.refresh_modes(); }
    }

    fn cycle_tab(&mut self, dir: i32) {
        let n = self.enabled.len() as i32;
        if n < 2 { return; }
        let i = self.enabled.iter().position(|a| *a == self.tab).unwrap_or(0) as i32;
        let t = self.enabled[((i + dir).rem_euclid(n)) as usize];
        self.set_tab(t, true);
        self.tap();
    }

    fn maybe_ping(&mut self) {
        if !self.enabled.contains(&AppId::Claude) { return; }
        if self.last_ping.map(|t| t.elapsed() > Duration::from_secs(600)).unwrap_or(true) {
            self.last_ping = Some(Instant::now());
            chat::ping_usage(self.chat_tx.clone(), self.pacer.waker());
        }
    }

    // ---------------- open / close ----------------
    /// The tab to open on: whatever the notch is showing right now, else the last one used.
    fn contextual_tab(&self) -> Option<AppId> {
        let pick = match self.layout {
            Layout::Compact(Live::Music) => Some(AppId::Music),
            Layout::Compact(Live::Calendar) => Some(AppId::Calendar),
            Layout::Compact(Live::Send) => Some(self.send_target),
            Layout::Banner => Some(AppId::Notifications),
            _ => None,
        };
        pick.filter(|a| self.enabled.contains(a))
            .or_else(|| AppId::from_key(&self.settings.last_app).filter(|a| self.enabled.contains(a)))
            .or(self.enabled.first().copied())
    }

    /// A message is on its way to an app (screenshot, then scripted keys).
    fn sending(&self) -> bool { self.job.is_some() || self.pending_shot.is_some() || self.shot_rx.is_some() }

    fn peek(&mut self) {
        // opening takes focus: mid-send it would catch the Return meant for the AI app
        if self.open || self.sending() { return; }
        if let Some(t) = self.contextual_tab() { self.set_tab(t, false); }
        self.open = true;
        self.pinned = false;
        self.screen_override = None;
        self.banner = None;
        self.take_focus();
        if self.tab == AppId::Claude { self.maybe_ping(); }
        if self.tab == AppId::Music { self.media.refresh_modes(); }
        if self.tab == AppId::Calendar && self.cal.access() == calendar::Access::NotAsked { self.cal.request_access(); }
    }

    fn open_panel(&mut self) { if !self.open { self.peek(); } if !self.open { return; } self.pinned = self.sticky(); }

    /// Does a click keep the current app open (until Esc / a click elsewhere)?
    fn sticky(&self) -> bool { self.settings.close_mode(self.tab) == settings::CloseMode::ClickAway }

    fn take_focus(&mut self) {
        unsafe {
            let front = NSWorkspace::sharedWorkspace().frontmostApplication();
            let ours = front.as_ref().map(|a| a.processIdentifier() == std::process::id() as i32).unwrap_or(false);
            if !ours { self.prev_app = front; }
            self.panel.setIgnoresMouseEvents(false);
            let app = NSApplication::sharedApplication(self.mtm);
            app.activate();
            app.activateIgnoringOtherApps(true);
            self.panel.makeKeyAndOrderFront(None);
        }
        // The field is still hidden while the panel springs open, and macOS won't focus a
        // hidden view, so focus it on the first frame it's visible (see apply_focus).
        self.want_focus = self.tab_field();
    }

    fn apply_focus(&mut self) {
        if !self.open || !self.tab_field() { self.want_focus = false; return; }
        unsafe {
            if self.ask.field.isHidden() {
                // never keep frames running for a field that won't show
                if self.focus_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(500) { self.want_focus = false; self.focus_since = None; }
                return;
            }
            self.focus_since = None;
            if !self.panel.isKeyWindow() { self.panel.makeKeyAndOrderFront(None); }
            if self.ask.field.currentEditor().is_none() { let _ = self.panel.makeFirstResponder(Some(&self.ask.field)); }
            if let Some(ed) = self.ask.field.currentEditor() {
                if let Ok(tv) = ed.downcast::<NSTextView>() { tv.setInsertionPointColor(Some(&NSColor::whiteColor())); }
                self.want_focus = false;
            }
        }
    }

    fn close_panel(&mut self) { self.close_panel_with(true); }

    /// Settings → Layout changed: show the island open so the change is visible, without taking
    /// focus from the Settings window. Each change extends it; it folds away a few seconds later.
    fn preview_layout(&mut self) {
        if !self.open {
            if let Some(t) = self.contextual_tab() { self.set_tab(t, false); }
            self.open = true;
            self.banner = None;
            self.screen_override = None;
        } else if self.preview_until.is_none() {
            return; // the user opened it themselves: it already shows the change
        }
        self.pinned = true;
        self.preview_until = Some(Instant::now() + Duration::from_millis(2600));
        self.pacer.wake_now();
    }

    fn close_panel_with(&mut self, restore_focus: bool) {
        if !self.open { return; }
        self.preview_until = None;
        let draft = self.field_text();
        self.remember(&draft);
        self.hist_pos = None;
        self.open = false;
        self.hover_in = None;
        self.hover_out = None;
        self.pinned = false;
        self.hover_hit = None;
        unsafe {
            self.panel.setIgnoresMouseEvents(true);
            self.panel.makeFirstResponder(None);
            // give focus back without hiding the window (hiding + re-showing caused a one-frame jump)
            // keep it (don't take): a quick reopen happens while we're still frontmost and must hand back to the same app.
            // Only when we actually have focus: a hover-only open never took it, and handing "back" then would
            // pull up whichever app we last took focus from (e.g. Safari from an hour ago).
            if restore_focus && NSApplication::sharedApplication(self.mtm).isActive() {
                // hand back to the app whose window is on top right now (what the user sees under the island);
                // the remembered app is only a fallback, it can be stale after quick reopens / tab switches
                let top = packs::front_other_app().and_then(|pid| NSRunningApplication::runningApplicationWithProcessIdentifier(pid));
                let target = top.or_else(|| self.prev_app.clone().filter(|a| !a.isTerminated()));
                if let Some(a) = target { a.activateWithOptions(NSApplicationActivationOptions::empty()); }
            }
        }
    }

    // ---------------- sending ----------------
    /// Return in a custom app's panel: run the highlighted row, else the field's action.
    fn submit_custom(&mut self) {
        let v = self.custom_view();
        let text = self.field_text();
        let t = text.trim().to_string();
        let tab = self.tab;
        if let Some(i) = self.sel.filter(|i| *i < v.rows.len()) { self.activate_row(i); return; }
        match &v.field {
            FieldMode::None => return,
            FieldMode::Pack(a) => {
                if t.is_empty() { return; }
                self.remember(&t);
                let keep = self.pk.keeps_open(tab.key(), a);
                self.pk.run(tab, a, &t, &packs::Fields::new(), keep);
                if keep { return; } // the list shows the result: stay open, keep the text
            }
            FieldMode::Commands => {
                if t.is_empty() { return; }
                match v.rows.iter().position(|r| !matches!(r.act, RowAct::Note)) { Some(i) => { self.activate_row(i); } None => {} }
                return;
            }
            FieldMode::Quick => {
                self.remember(&t);
                if t.is_empty() { apps::open_app(tab); } else { apps::run_action(tab, &t); }
            }
        }
        self.hist_pos = None;
        unsafe { self.ask.field.setStringValue(&ns("")); }
        self.cache[1] = -1;
        self.prev_app = None; // the other app is coming forward
        self.close_panel();
    }

    /// Click / Return on a row of a custom app's panel.
    fn activate_row(&mut self, i: usize) {
        let v = self.custom_view();
        let tab = self.tab;
        let Some(r) = v.rows.get(i) else { return };
        match &r.act {
            RowAct::Note => return,
            RowAct::OpenApp => apps::open_app(tab),
            RowAct::Doc(p) => self.pk.open_doc(tab, p.clone()),
            RowAct::Window(idx, t) => self.pk.raise(tab, *idx, t.clone()),
            RowAct::Command(path) => self.pk.press(tab, path.clone()),
            RowAct::Pack(a, f) => self.pk.run(tab, a, "", f, false),
        }
        unsafe { self.ask.field.setStringValue(&ns("")); }
        self.cache[1] = -1;
        self.prev_app = None;
        self.close_panel();
    }

    /// One of the (up to 3) pills in a custom app's header.
    fn custom_button(&mut self, i: usize) {
        let v = self.custom_view();
        let tab = self.tab;
        let Some((_, act)) = v.buttons.get(i) else { return };
        match act {
            BtnAct::Pack(a) => self.pk.run(tab, a, "", &packs::Fields::new(), false),
            BtnAct::Open => apps::open_app(tab),
            BtnAct::Press(p) => self.pk.press(tab, p.clone()),
            // stays open so you can see how it went
            BtnAct::Shell(label, run) => { self.pk.run_command(tab.key(), label, run); return; }
        }
        self.prev_app = None;
        self.close_panel();
    }

    /// ↑/↓ in a custom panel moves a highlight through its rows. False if there's nothing to move through.
    fn nav_rows(&mut self, dir: i32) -> bool {
        if !self.tab.is_custom() { return false; }
        let v = self.custom_view();
        if matches!(v.field, FieldMode::None | FieldMode::Quick) { return false; }
        let n = v.rows.iter().take_while(|r| !matches!(r.act, RowAct::Note)).count();
        if n == 0 { return false; }
        self.sel = match (self.sel, dir) {
            (None, d) if d > 0 => Some(0),
            (None, _) => Some(n - 1),
            (Some(i), d) if d > 0 => Some((i + 1).min(n - 1)),
            (Some(0), _) => None,
            (Some(i), _) => Some(i - 1),
        };
        true
    }

    fn tab_field(&self) -> bool {
        if self.tab.is_custom() { self.custom_view().field != FieldMode::None } else { self.tab.has_field() }
    }

    /// The custom panel's content for the current tab (cached until something it depends on changes).
    fn custom_view(&self) -> Rc<CustomView> {
        let q = self.field_text();
        let notes = self.custom_notifs();
        let nh = notes.iter().fold(0u64, |a, n| a.wrapping_mul(31).wrapping_add(n.id as u64)) ^ if notes.is_empty() { 0 } else { (now_unix() / 60.0) as u64 };
        let sig: CustomSig = (self.tab, self.pk.gen, q.clone(), nh, self.custom_installed);
        if let Some((s, v)) = &*self.cview.borrow() { if *s == sig { return v.clone(); } }
        let v = Rc::new(self.build_custom(&q, &notes));
        *self.cview.borrow_mut() = Some((sig, v.clone()));
        v
    }

    fn build_custom(&self, q: &str, notes: &[notifs::Notif]) -> CustomView {
        use packs::fill;
        let max_rows = self.app_rows();
        let tab = self.tab;
        let key = tab.key();
        let man = self.pk.manifest_cached(key);
        let panel = self.pk.panel(key);
        let running = panel.map(|p| p.running).unwrap_or(false);
        let empty_g = packs::Generic::default();
        let g = panel.map(|p| &p.generic).unwrap_or(&empty_g);
        let name = tab.title();

        let (field, placeholder) = if let Some(f) = man.as_ref().and_then(|m| m.field.as_ref()) {
            (FieldMode::Pack(f.action.clone()), if f.placeholder.is_empty() { format!("Search {name}…") } else { f.placeholder.clone() })
        } else if tab.action().is_some() { (FieldMode::Quick, tab.placeholder().to_string()) }
        else if running && tab.bundle().is_some() { (FieldMode::Commands, format!("Search {name} commands…")) }
        else { (FieldMode::None, String::new()) };

        // status line
        let mut status = if tab.bundle().is_some() && self.custom_installed {
            if running {
                match g.windows.len() { 0 => "Running".to_string(), 1 => "Running · 1 window".to_string(), n => format!("Running · {n} windows") }
            } else { "Not running".to_string() }
        } else if tab.url().is_some() { "Opens in your browser".to_string() } else { "Not installed".to_string() };
        if let Some(st) = man.as_ref().and_then(|m| m.status.as_ref()) {
            let text = match &st.source {
                None => Some(st.text.clone()),
                Some(src) => self.pk.source(key, src).and_then(|d| d.rows.first()).map(|r| if st.text.is_empty() { r.get("text").cloned().unwrap_or_default() } else { fill(&st.text, r) }),
            };
            if let Some(t) = text.filter(|t| !t.trim().is_empty()) { status = t; }
        }
        if let Some(t) = self.pk.command_status(key) { status = t.to_string(); }
        if !notes.is_empty() { status.push_str(&format!(" · {} notification{}", notes.len(), if notes.len() == 1 { "" } else { "s" })); }

        // rows
        let mut rows: Vec<UiRow> = Vec::new();
        let mut pending = false;
        if field == FieldMode::Commands && !q.trim().is_empty() {
            let mut m: Vec<(u32, usize)> = g.commands.iter().enumerate().filter_map(|(i, c)| packs::score(q, &c.title).map(|sc| (sc, i))).collect();
            m.sort_by(|a, b| b.0.cmp(&a.0).then(g.commands[a.1].title.len().cmp(&g.commands[b.1].title.len())).then(a.1.cmp(&b.1)));
            for (_, i) in m.into_iter().take(max_rows) {
                let c = &g.commands[i];
                rows.push(UiRow { title: c.title.clone(), sub: c.path[..c.path.len() - 1].join(" › "), detail: String::new(), icon: RowIcon::Symbol("command".into()), act: RowAct::Command(c.path.clone()) });
            }
            if rows.is_empty() { rows.push(UiRow::note(if g.commands.is_empty() { "Loading commands…" } else { "No matching commands" })); }
        } else if let Some(l) = man.as_ref().and_then(|m| m.list.as_ref()) {
            match self.pk.source(key, &l.source) {
                Some(d) => {
                    for f in d.rows.iter().take(max_rows) {
                        let icon = if l.icon.is_empty() { RowIcon::App } else { RowIcon::Symbol(fill(&l.icon, f)) };
                        rows.push(UiRow { title: fill(&l.title, f), sub: fill(&l.subtitle, f), detail: fill(&l.detail, f), icon,
                            act: if l.on_click.is_empty() { RowAct::OpenApp } else { RowAct::Pack(l.on_click.clone(), f.clone()) } });
                    }
                }
                None => pending = running || tab.bundle().is_none(),
            }
        }
        if rows.is_empty() && !pending {
            // the generic mix: notifications, recent documents, windows
            let mut left = max_rows;
            for n in notes.iter().take(2) {
                let title = if n.subtitle.is_empty() { n.title.clone() } else { format!("{} · {}", n.title, n.subtitle) };
                rows.push(UiRow { title, sub: n.body.replace('\n', " "), detail: ago(n.date), icon: RowIcon::Bundle(n.bundle.clone()), act: RowAct::OpenApp });
                left -= 1;
            }
            let doc_cap = if g.windows.is_empty() { left } else { left.saturating_sub(1).min(2) };
            for d in g.docs.iter().take(doc_cap) {
                rows.push(UiRow { title: d.name.clone(), sub: d.dir.clone(), detail: String::new(), icon: RowIcon::File(d.path.clone()), act: RowAct::Doc(d.path.clone()) });
                left -= 1;
            }
            for (i, w) in g.windows.iter().enumerate().take(left) {
                rows.push(UiRow { title: w.title.clone(), sub: "Window".into(), detail: String::new(), icon: RowIcon::App, act: RowAct::Window(i, w.title.clone()) });
            }
            if rows.is_empty() {
                if let Some(l) = man.as_ref().and_then(|m| m.list.as_ref()) {
                    let err = self.pk.source(key, &l.source).and_then(|d| d.err.clone());
                    if let Some(e) = err { rows.push(UiRow::note(&e)); } else if !l.empty.is_empty() { rows.push(UiRow::note(&l.empty)); }
                }
            }
        }

        // buttons
        let mut buttons: Vec<(String, BtnAct)> = Vec::new();
        let open_label = if running || tab.bundle().is_none() || !self.custom_installed { "Open" } else { "Launch" };
        let own = self.settings.commands_for(key);
        match man.as_ref().filter(|m| !m.buttons.is_empty() && own.is_empty()) {
            Some(m) => {
                for b in m.buttons.iter().take(3) { buttons.push((b.label.clone(), BtnAct::Pack(b.action.clone()))); }
                let has_open = m.buttons.iter().any(|b| matches!(m.actions.get(&b.action), Some(packs::ActionSpec::Open)));
                if buttons.len() < 3 && !has_open { buttons.push((open_label.into(), BtnAct::Open)); }
            }
            None => {
                if let Some(p) = &g.new_item { buttons.push(("New".into(), BtnAct::Press(p.clone()))); }
                buttons.push((open_label.into(), BtnAct::Open));
            }
        }
        // your own commands replace the pack's / generic pills; "Open" stays if there is room
        if !own.is_empty() {
            buttons = own.into_iter().map(|(l, r)| (l.clone(), BtnAct::Shell(l, r))).collect();
            if buttons.len() < 3 { buttons.push((open_label.into(), BtnAct::Open)); }
        }
        CustomView { field, placeholder, status, rows, buttons }
    }

    fn submit(&mut self) {
        if self.tab.is_custom() { self.submit_custom(); return; }
        if !self.tab.is_ai() { return; }
        let text = self.field_text();
        let attach = self.will_attach();
        if text.trim().is_empty() && !attach { return; }
        if std::env::var_os("NI_DEBUG").is_some() { // why a screenshot was (not) attached; never the text itself
            eprintln!("[send] {} attach={attach} override={:?} smart={} wants={} chars={}", now_unix() as u64, self.screen_override, self.settings.smart_screen, ask::wants_screen(&text), text.chars().count());
        }
        self.remember(&text);
        self.hist_pos = None;
        unsafe { self.ask.field.setStringValue(&ns("")); }
        self.screen_override = None;
        self.send_target = self.tab;
        set_app_icon(&self.compact.icon, self.tab);
        self.prev_app = None; // we're about to switch to the AI app anyway
        self.close_panel();
        self.hover_hold = true;
        if attach {
            // ScreenCaptureKit leaves the island out of the picture; a permission prompt
            // belongs to us and stays up until answered, so we wait for it (up to 2 min).
            self.pending_shot = Some((Instant::now() + Duration::from_millis(120), text));
        } else {
            self.job = Some(ask::SendJob::new(self.send_target, text, None, self.settings.auto_send));
        }
    }

    // ---------------- history ----------------
    /// Keeps a message (sent or draft) for ↑. A draft that grew into the next one is replaced, not duplicated.
    fn remember(&mut self, text: &str) {
        let t = text.trim();
        if t.is_empty() { return; }
        if self.history.last().map(|l| l == t).unwrap_or(false) { return; }
        if let Some(l) = self.history.last() { if t.starts_with(l.as_str()) || l.starts_with(t) { self.history.pop(); } }
        self.history.retain(|h| h != t);
        self.history.push(t.to_string());
        let n = self.history.len();
        if n > HISTORY_MAX { self.history.drain(..n - HISTORY_MAX); }
        save_history(&self.history);
    }

    /// ↑ (older) / ↓ (newer) through history; ↓ past the newest brings back what you were typing.
    fn browse_history(&mut self, older: bool) {
        if !self.tab_field() || self.history.is_empty() { return; }
        let cur = self.field_text();
        // typing after recalling something starts a fresh browse from the top
        if let Some((i, _)) = &self.hist_pos { if self.history.get(*i).map(|h| *h != cur).unwrap_or(true) { self.hist_pos = None; } }
        let next = match (&self.hist_pos, older) {
            (None, true) => {
                let mut i = self.history.len() - 1;
                if self.history[i] == cur.trim() && i > 0 { i -= 1; } else if self.history[i] == cur.trim() { return; }
                Some((i, cur.clone()))
            }
            (None, false) => return,
            (Some((i, stash)), true) => Some((i.saturating_sub(1), stash.clone())),
            (Some((i, stash)), false) => if i + 1 < self.history.len() { Some((i + 1, stash.clone())) } else {
                let stash = stash.clone();
                self.hist_pos = None;
                self.set_field(&stash);
                return;
            },
        };
        if let Some((i, stash)) = next {
            let t = self.history[i].clone();
            self.hist_pos = Some((i, stash));
            self.set_field(&t);
        }
    }

    fn set_field(&mut self, t: &str) {
        unsafe {
            self.ask.field.setStringValue(&ns(t));
            if let Some(ed) = self.ask.field.currentEditor() { ed.setSelectedRange(NSRange::new(t.encode_utf16().count(), 0)); }
        }
        self.cache[1] = -1; // send button readiness
    }

    fn drain_usage(&mut self) {
        while let Ok((_, ev)) = self.chat_rx.try_recv() {
            if let ChatEv::Usage { five, week, .. } = ev {
                if five >= 0.0 { self.five = five; }
                if week >= 0.0 { self.week = week; }
                if (self.settings.last_five - self.five).abs() > 0.001 || (self.settings.last_week - self.week).abs() > 0.001 {
                    self.settings.last_five = self.five;
                    self.settings.last_week = self.week;
                    self.settings.save();
                }
            }
        }
    }

    // ---------------- backends ----------------
    fn poll_backends(&mut self) {
        if self.media.poll() {
            let (ver, path) = { let st = self.media.state(); (st.art_version, st.art_path.clone()) };
            if ver != self.art_version {
                self.art_version = ver;
                self.art_img = path.and_then(|p| unsafe { NSImage::initWithContentsOfFile(NSImage::alloc(), &ns(&p)) });
                let tint = self.art_img.as_ref().map(|i| art_tint(i)).unwrap_or((1.0, 1.0, 1.0));
                let glow = self.art_img.as_ref().and_then(|i| glow_image(i));
                unsafe {
                    self.music.art.setImage(self.art_img.as_deref());
                    self.compact.art.setImage(self.art_img.as_deref());
                    self.music.glow.setImage(glow.as_deref());
                }
                self.music_tint = tint;
                self.music_key = -1;
                let c = srgb(tint);
                for b in &self.music.eq { set_layer_color(b, &c); }
                for b in &self.compact.bars { set_layer_color(b, &c); }
            }
        }
        let fresh = self.notifs.poll();
        if let Some(n) = fresh.into_iter().last() {
            if self.settings.notif_banners && !self.open && self.enabled.contains(&AppId::Notifications) {
                let img = self.icon_for_bundle(&n.bundle);
                unsafe { self.banner_v.icon.setImage(img.as_deref()); }
                self.banner = Some((n, Instant::now()));
                self.tap();
            }
        }
        self.cal.poll();
        if self.updater.poll() {
            let st = self.updater.state().clone();
            if let updater::State::Failed(m) = &st { self.notice = Some((m.clone(), Instant::now())); }
            if let updater::State::Available { version, .. } = &st {
                let title = format!("Notch Island {version} is available");
                self.upd.title.set(&title);
            }
            if let updater::State::Available { notes, .. } = &st {
                let first = notes.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("A new version is ready to install.").to_string();
                self.upd.sub.set(&first);
            }
            if !matches!(st, updater::State::Available { skipped: false, .. }) { self.prompt_at = None; self.prompt_tucked = false; }
            if let Some(w) = &self.settings_win { w.set_update_status(&self.updater.status_line(), matches!(st, updater::State::Available { .. })); }
        }
        if self.updater.should_quit() {
            settings::cleanup_socket();
            unsafe { NSApplication::sharedApplication(self.mtm).terminate(None); }
        }
    }

    fn update_pending(&self) -> bool { matches!(self.updater.state(), updater::State::Available { .. }) }
    fn update_busy(&self) -> Option<f64> {
        match self.updater.state() { updater::State::Downloading(f) => Some(*f), updater::State::Installing => Some(-1.0), _ => None }
    }
    fn start_update(&mut self) {
        self.updater.install();
        self.prompt_at = None;
        self.prompt_tucked = false;
        self.tap();
    }

    /// An event starting within 10 minutes shows in the closed notch. Returns seconds until this needs checking again.
    fn update_cal_live(&mut self) -> Option<f64> {
        if !self.enabled.contains(&AppId::Calendar) { self.cal_live = None; return None; }
        let now = now_unix();
        let next = self.cal.upcoming().iter().find(|e| !e.all_day && e.start > now - 60.0).cloned();
        match next {
            Some(e) if e.start - now <= 600.0 => {
                let to_minute = { let left = e.start - now; let r = left.rem_euclid(60.0); if r < 0.5 { 60.0 } else { r } };
                self.cal_live = Some(e);
                Some(to_minute)
            }
            Some(e) => { self.cal_live = None; Some(e.start - 600.0 - now) }
            None => { self.cal_live = None; None }
        }
    }

    // ---------------- frame ----------------
    fn tick(&mut self) -> Wants {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64().clamp(0.001, 0.05);
        self.last_tick = now;
        let mut later = f64::INFINITY; // seconds until something time-based needs a tick
        let mut soon = |t: f64| { if t < later { later = t; } };

        // settings
        let adds = library::take_adds();
        if !adds.is_empty() { self.add_apps(adds); }
        if let Some(l) = &mut self.library { l.poll(); }
        let actions: Vec<isize> = ACTIONS.with(|a| a.borrow_mut().drain(..).collect());
        if !actions.is_empty() { self.handle_settings(actions); }
        while self.settings_rx.try_recv().is_ok() { self.open_settings(); }
        if self.dock_shown {
            if self.settings_win.as_ref().map(|w| !w.is_visible()).unwrap_or(true) && !self.library.as_ref().map(|l| l.is_visible()).unwrap_or(false) {
                self.handle_settings(vec![]);
                unsafe { NSApplication::sharedApplication(self.mtm).setActivationPolicy(NSApplicationActivationPolicy::Accessory); }
                self.dock_shown = false;
            } else { soon(1.0); } // notice the window closing (no close callback wired)
        }

        // keys from the panel
        match self.key_code.replace(0) {
            1 => self.submit(),
            2 => self.close_panel(),
            3 => self.cycle_tab(1),
            4 => self.cycle_tab(-1),
            5 => { if self.tab == AppId::Music { self.media.command(media::Cmd::PlayPause); } }
            6 => { if !self.nav_rows(-1) { self.browse_history(true) } }
            7 => { if !self.nav_rows(1) { self.browse_history(false) } }
            k @ 10..=18 => { if let Some(&t) = self.enabled.get((k - 10) as usize) { self.set_tab(t, true); self.tap(); } }
            _ => {}
        }

        self.poll_backends();
        self.drain_usage();
        if self.pk.poll() { if let Some(n) = self.pk.take_notice() { self.notice = Some((n, now)); } }
        // the panel opened on a custom app: refresh its pack data and generic features (once per opening)
        let want = if self.open && self.tab.is_custom() { Some(self.tab) } else { None };
        if want != self.pk_active {
            self.pk_active = want;
            self.sel = None;
            if let Some(t) = want { self.pk.on_open(t); }
        }
        // command search: read the app's whole menu bar only once the user types (cached by packs)
        if want.is_some() && !self.field_text().is_empty() && self.custom_view().field == FieldMode::Commands { self.pk.need_commands(self.tab); }
        // a field that appears while the panel is open (the app turned out to be running) gets focus
        let has_f = self.open && self.tab_field();
        if has_f && !self.field_was { self.want_focus = true; }
        self.field_was = has_f;

        // screenshot + send job
        if let Some((at, _)) = &self.pending_shot {
            if now >= *at {
                let (_, text) = self.pending_shot.take().unwrap();
                let path = format!("/tmp/dynamic-island-{}.png", std::process::id());
                let rx = ask::capture_async(path.clone(), self.pacer.waker());
                self.shot_rx = Some((rx, text, path, now));
            } else { soon(at.duration_since(now).as_secs_f64()); }
        }
        let shot_result = match &self.shot_rx {
            Some((rx, _, _, started)) => match rx.try_recv() {
                Ok(ok) => Some(ok),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(false),
                Err(_) if started.elapsed() > Duration::from_secs(120) => Some(false),
                Err(_) => None,
            },
            None => None,
        };
        if let Some(ok) = shot_result {
            let (_, text, path, _) = self.shot_rx.take().unwrap();
            if !ok { self.notice = Some(("Couldn't capture the screen. Check Screen Recording for Dynamic Island. Sent as text.".into(), now)); }
            self.job = Some(ask::SendJob::new(self.send_target, text, if ok { Some(path) } else { None }, self.settings.auto_send));
        }
        if let Some(job) = &mut self.job {
            job.advance();
            if job.done() {
                if let Some(n) = job.notice.take() { self.notice = Some((n, now)); } else { self.sent_at = Some(now); self.tap(); }
                self.job = None;
                if self.send_target == AppId::Claude { self.ping_at = Some(now + Duration::from_secs(25)); }
            }
        }
        let mut expire = |t: Option<Instant>, d: f64| -> bool {
            match t { Some(t) => { let left = d - t.elapsed().as_secs_f64(); if left <= 0.0 { true } else { soon(left); false } } None => false }
        };
        if expire(self.notice.as_ref().map(|n| n.1), 7.0) { self.notice = None; }
        if expire(self.sent_at, 1.8) { self.sent_at = None; }
        if expire(self.banner.as_ref().map(|b| b.1), 5.0) { self.banner = None; }
        if let Some(t) = self.ping_at {
            if now >= t { self.ping_at = None; self.last_ping = None; self.maybe_ping(); } else { soon(t.duration_since(now).as_secs_f64()); }
        }
        if let Some(t) = self.update_cal_live() { soon(t.max(1.0)); }
        if let Some(t) = self.preview_until {
            if now >= t {
                self.preview_until = None;
                self.pinned = false;
                // fold away unless the pointer is on it (then it behaves like a normal hover)
                let (zw, zh, _) = self.size_of(Layout::Open);
                let z = self.frame_at(zw, zh);
                let m = unsafe { NSEvent::mouseLocation() };
                let over = m.x >= z.origin.x && m.x <= z.origin.x + z.size.width && m.y >= z.origin.y;
                if !over { self.close_panel_with(false); }
            } else { soon(t.duration_since(now).as_secs_f64()); }
        }

        // hover: peek out, slide away when the mouse leaves (unless pinned by a click)
        let mouse = unsafe { NSEvent::mouseLocation() };
        {
            let (zw, zh, _) = self.size_of(if self.open { Layout::Open } else { self.layout });
            let z = self.frame_at(zw, zh);
            // Settings → Layout → Open / Close sensitivity; drop-downs keep a fixed margin
            let (pad_x, pad_y) = if self.open { let p = self.settings.layout.leave_pad(); (p, p) }
                else if matches!(self.layout, Layout::Idle | Layout::Compact(_)) { self.settings.layout.hover_pad(zw, zh) }
                else { (2.0, 2.0) };
            let over = mouse.x >= z.origin.x - pad_x && mouse.x <= z.origin.x + z.size.width + pad_x
                && mouse.y >= z.origin.y - pad_y && mouse.y <= z.origin.y + z.size.height + 1.0;
            if over {
                self.hover_out = None;
                let since = *self.hover_in.get_or_insert(now);
                if !self.open && !self.hover_hold && !self.sending() {
                    let left = self.settings.layout.hover_delays().0 - since.elapsed().as_secs_f64();
                    if left <= 0.0 { self.peek(); } else { soon(left); }
                }
            } else {
                self.hover_in = None;
                self.hover_hold = false;
                // typing counts as a click for apps that stay open after one (the draft is in history anyway)
                if self.open && !self.pinned && self.tab_field() && self.sticky() && !self.field_text().trim().is_empty() { self.pinned = true; }
                if self.open && !self.pinned {
                    let since = *self.hover_out.get_or_insert(now);
                    let left = self.settings.layout.hover_delays().1 - since.elapsed().as_secs_f64();
                    if left <= 0.0 { self.close_panel(); } else { soon(left); }
                }
            }
        }

        // update prompt: drops down once per version, tucks into a small badge after 25 s if ignored
        let wants_prompt = matches!(self.updater.state(), updater::State::Available { skipped: false, .. }) && !self.open && !self.prompt_tucked;
        if wants_prompt {
            let at = *self.prompt_at.get_or_insert(now);
            let left = 25.0 - at.elapsed().as_secs_f64();
            if left <= 0.0 && !self.hover_in.is_some() { self.prompt_tucked = true; } else { soon(left.max(0.5)); }
        }
        let prompt = wants_prompt && !self.prompt_tucked;
        let music_live = self.settings.music_live && self.enabled.contains(&AppId::Music) && self.media.state().playing;
        self.layout = if self.open { Layout::Open }
            else if self.job.is_some() || self.pending_shot.is_some() || self.shot_rx.is_some() || self.sent_at.is_some() || self.notice.is_some() { Layout::Compact(Live::Send) }
            else if self.banner.is_some() { Layout::Banner }
            else if self.update_busy().is_some() { Layout::Compact(Live::Update) }
            else if prompt { Layout::Prompt }
            else if self.cal_live.is_some() { Layout::Compact(Live::Calendar) }
            else if music_live { Layout::Compact(Live::Music) }
            else if self.prompt_tucked && matches!(self.updater.state(), updater::State::Available { skipped: false, .. }) { Layout::Compact(Live::Update) }
            else { Layout::Idle };

        // the prompt and banner sit over the menu bar: catch their clicks so they don't fall through
        // (non-activating panel, so this never steals focus); otherwise only the open panel takes the mouse
        let want_mouse = self.open || matches!(self.layout, Layout::Prompt | Layout::Banner);
        unsafe { if self.panel.ignoresMouseEvents() == want_mouse { self.panel.setIgnoresMouseEvents(!want_mouse); } }

        // the pacer wakes us for mouse activity around whatever the island currently occupies
        {
            let (zw, zh, _) = self.size_of(self.layout);
            let z = self.frame_at(zw.max(self.w.x), zh.max(self.h.x));
            // must cover the hover test's padding (Close sensitivity while open), or leaving slowly never wakes us to close
            let pad = HOVER_PAD.max(self.settings.layout.leave_pad()) + 2.0;
            self.pacer.set_zone(rect(z.origin.x - pad, z.origin.y - pad, z.size.width + 2.0 * pad, z.size.height + pad));
            self.pacer.set_zone_click_outside(self.open);
        }

        let (tw, th, tr) = self.size_of(self.layout);
        // fold-away (content fades first, then the shape tucks in) is only for actually closing; an open
        // panel that gets smaller (size slider, shorter tab) resizes right away, content and shape together
        let closing = th < self.h.x - 0.5 && self.layout != Layout::Open;
        // Settings → Layout → Animation speed: scales time for the shape springs and content fades
        let adt = (dt * self.settings.layout.speed_k()).min(0.06);
        if closing {
            // content fades first (see vis_open below), then the shape tucks back with a soft bounce
            if self.vis_open <= 0.35 && self.vis_banner <= 0.35 && self.vis_prompt <= 0.35 {
                self.w.step(tw, adt, 0.36, 0.74);
                self.h.step(th, adt, 0.34, 0.80);
                self.r.step(tr, adt, 0.34, 0.95);
            }
        } else {
            self.w.step(tw, adt, 0.42, 0.84);
            self.h.step(th, adt, 0.40, 0.88);
            self.r.step(tr, adt, 0.42, 1.0);
        }
        self.bump.step(0.0, dt, 0.22, 0.7);
        let W = px((self.w.x + self.bump.x * 8.0).max(10.0));
        let H = px((self.h.x + self.bump.x * 2.0).max(10.0));
        let R = self.r.x.clamp(4.0, H);
        let p = ((H - self.nh) / (th.max(self.nh + 1.0) - self.nh)).clamp(0.0, 1.0);

        unsafe {
            let f = self.frame_at(W, H);
            let cur = self.panel.frame();
            if cur.size.width != f.size.width || cur.size.height != f.size.height || cur.origin.x != f.origin.x || cur.origin.y != f.origin.y {
                self.panel.setFrame_display(f, true);
            }
            let big = matches!(self.layout, Layout::Open | Layout::Banner | Layout::Prompt);
            let key = ((0.14 * self.vis_open.max(self.vis_banner).max(self.vis_prompt).max(if big { smooth(0.3, 1.0, p) } else { 0.0 })) * 100.0).round() / 100.0;
            let shape_now = (W, H, (R * 2.0).round() / 2.0, key);
            if shape_now != self.last_shape {
                self.last_shape = shape_now;
                self.shape.setFrame(rect(0.0, 0.0, W, H + R));
                if (self.shape.cornerRadius() - R).abs() > 0.1 { self.shape.setCornerRadius(R); }
                self.shape.setBorderWidth(if key > 0.01 { 1.0 } else { 0.0 });
                if key > 0.01 { self.shape.setBorderColor(&white(key)); }
            }
        }

        let fast = 1.0 - (-adt * 26.0).exp();
        let k_open = if self.layout == Layout::Open { 1.0 - (-adt * 16.0).exp() } else { fast };
        let k_ban = if self.layout == Layout::Banner { 1.0 - (-adt * 14.0).exp() } else { fast };
        approach(&mut self.vis_open, (self.layout == Layout::Open) as i32 as f64, k_open);
        approach(&mut self.vis_compact, matches!(self.layout, Layout::Compact(_)) as i32 as f64, fast);
        // drop-downs wait for the open panel's content to fade first, so the two never overlap
        let clear = self.vis_open < 0.12;
        approach(&mut self.vis_banner, (self.layout == Layout::Banner && clear) as i32 as f64, k_ban);
        approach(&mut self.tab_in, 1.0, 1.0 - (-dt * 18.0).exp());
        let k_pr = if self.layout == Layout::Prompt { 1.0 - (-adt * 14.0).exp() } else { fast };
        approach(&mut self.vis_prompt, (self.layout == Layout::Prompt && clear) as i32 as f64, k_pr);

        self.hits.clear();
        self.layout_open(W, H, if self.layout == Layout::Open { p } else { 1.0 }, dt);
        self.layout_compact(W, H);
        self.layout_banner(W, H, if self.layout == Layout::Banner { p } else { 1.0 });
        self.layout_prompt(W, H, if self.layout == Layout::Prompt { p } else { 1.0 });
        if self.want_focus { self.apply_focus(); }

        // pointer: hover highlight + clicks (the pacer queues clicks, so quick ones are never missed)
        let actual = self.frame_at(W, H);
        let local = |pt: NSPoint| (pt.x - actual.origin.x, (actual.origin.y + actual.size.height) - pt.y);
        let (lx, ly) = local(mouse);
        self.hover_hit = if self.open || self.layout == Layout::Prompt { self.hits.iter().find(|(r, _)| in_rect(r, lx, ly)).map(|(_, h)| *h) } else { None };
        self.layout_hover(H);
        for ev in self.pacer.take_events() {
            if ev.kind != pacer::MouseKind::LeftDown { continue; }
            let inside = ev.at.x >= actual.origin.x && ev.at.x <= actual.origin.x + actual.size.width && ev.at.y >= actual.origin.y - 1.0;
            if inside { let (x, y) = local(ev.at); self.on_click(x, y); }
            else if self.open { self.close_panel(); }
        }

        // music progress ticks once a second, only while it's on screen
        if self.open && self.tab == AppId::Music && self.media.state().playing {
            let st = self.media.state();
            let pos = st.position + (now_unix() - st.position_at);
            soon((1.0 - pos.fract()).max(0.05));
        }

        // ---- what do we need next? ----
        let moving = !(self.w.settled() && self.h.settled() && self.r.settled() && self.bump.settled() && self.tab_x.settled())
            || ![0.0, 1.0].contains(&self.vis_open) || ![0.0, 1.0].contains(&self.vis_compact)
            || ![0.0, 1.0].contains(&self.vis_banner) || ![0.0, 1.0].contains(&self.vis_prompt) || self.tab_in < 1.0 || self.want_focus;
        if moving { return Wants::Frame; }
        if let Some(t) = self.job.as_ref().and_then(|j| j.next_at()) { soon(t.saturating_duration_since(now).as_secs_f64()); }
        // spinners (sending, installing) only last a few seconds: 30 fps is plenty for a 9 pt wheel
        let spinning = ((self.job.is_some() || self.shot_rx.is_some() || self.pending_shot.is_some()) && self.vis_compact > 0.0)
            || self.update_busy() == Some(-1.0);
        if spinning { soon(1.0 / 30.0); }
        if let Some(t) = self.save_at {
            let left = t.saturating_duration_since(now).as_secs_f64();
            if left <= 0.0 { self.save_at = None; self.settings.save(); } else { soon(left); }
        } // the send job steps every ~80 ms; the spinner repaints with it
        if later.is_finite() { Wants::After(Duration::from_secs_f64(later.clamp(0.008, 3600.0))) } else { Wants::Idle }
    }

    fn layout_tabs(&mut self, W: f64, H: f64, d: f64, dt: f64) {
        let s = self.s();
        let pw = self.pw();
        let el = (W - pw) / 2.0;
        let show = self.show_tabs() && d > 0.01;
        let step = self.tab_step();
        let ic = 20.0 * s;
        let (x0, y) = if self.tabs_in_ear() {
            (el + 16.0 * s, (self.nh - step) / 2.0 + 1.0)
        } else {
            let total = self.enabled.len() as f64 * step;
            (el + (pw - total) / 2.0, self.nh + 6.0 * s)
        };
        let sel_i = self.enabled.iter().position(|a| *a == self.tab).unwrap_or(0) as f64;
        let target = x0 + sel_i * step;
        if !show { self.tab_x = Spring { x: target, v: 0.0 }; } else { self.tab_x.step(target, dt, 0.30, 0.78); }
        place(&self.tab_sel, self.tab_x.x + 1.0, y + 1.0, step - 2.0, step - 2.0, H, if show { d } else { 0.0 });
        for i in 0..self.enabled.len() {
            let a = self.enabled[i];
            let Some((_, v)) = self.tabs.iter().find(|t| t.0 == a) else { continue };
            let x = x0 + i as f64 * step;
            let sel = a == self.tab;
            let hov = self.hover_hit == Some(Hit::Tab(a));
            place(v, x + (step - ic) / 2.0, y + (step - ic) / 2.0, ic, ic, H, if show { d * if sel || hov { 1.0 } else { 0.5 } } else { 0.0 });
            if show && d > 0.5 { self.hits.push((rect(x, y, step, step), Hit::Tab(a))); }
        }
    }

    fn layout_open(&mut self, W: f64, H: f64, p: f64, dt: f64) {
        let s = self.s();
        let d = self.vis_open * smooth(0.55, 1.0, p);
        let pw = self.pw();
        let el = (W - pw) / 2.0;
        let m = 18.0 * s;
        let top = self.content_top();
        let tab = self.tab;
        let fade = d * smooth(0.0, 1.0, self.tab_in);

        self.layout_tabs(W, H, d, dt);

        // right ear: settings gear, and the Claude usage wheel
        let gs = 16.0 * s;
        let gx = el + pw - m - gs;
        let gy = (self.nh - gs) / 2.0 + 1.0;
        place(&self.gear, gx, gy, gs, gs, H, d * if self.hover_hit == Some(Hit::Gear) { 1.0 } else { 0.6 });
        let rs = 16.0 * s;
        self.ring.set_spin(-1.0);
        self.ring.set_pct(self.five);
        let ring_on = tab == AppId::Claude;
        place(&self.ring, gx - 12.0 * s - rs, (self.nh - rs) / 2.0 + 1.0, rs, rs, H, if ring_on { d } else { 0.0 });
        if d > 0.5 { self.hits.push((rect(gx - 7.0, gy - 7.0, gs + 14.0, gs + 14.0), Hit::Gear)); }
        // update badge: a skipped (or ignored) update stays one click away
        let bx = gx - 12.0 * s - rs - if ring_on { 12.0 * s + rs } else { 0.0 };
        let by = (self.nh - rs) / 2.0 + 1.0;
        let busy = self.update_busy();
        let pending = self.update_pending();
        let hov = self.hover_hit == Some(Hit::Badge);
        place(&self.upd.badge, bx, by, rs, rs, H, if pending && busy.is_none() { d * if hov { 1.0 } else { 0.85 } } else { 0.0 });
        if let Some(f) = busy { self.upd.badge_ring.set_spin(if f < 0.0 { (self.start.elapsed().as_secs_f64() * 300.0) % 360.0 } else { -1.0 }); self.upd.badge_ring.set_pct(f.max(0.02)); }
        place(&self.upd.badge_ring, bx, by, rs, rs, H, if busy.is_some() { d } else { 0.0 });
        if pending && busy.is_none() && d > 0.5 { self.hits.push((rect(bx - 6.0, by - 6.0, rs + 12.0, rs + 12.0), Hit::Badge)); }

        if self.enabled.is_empty() {
            self.hide_ai(H, false); self.hide_music(H); self.hide_notifs(H); self.hide_cal(H); self.hide_custom(H);
            self.layout_empty(el, top, pw, H, d, "No apps in your island yet", "Pick the apps you want in Settings.", Some("Open Settings"));
            return;
        }

        if tab.is_ai() { self.layout_ask(el, top, pw, H, fade); } else { self.hide_ai(H, tab.is_custom() && self.tab_field()); }
        if tab == AppId::Music { self.layout_music(el, top, pw, H, fade); } else { self.hide_music(H); }
        let mut generic = false;
        if tab == AppId::Notifications { generic = self.layout_notifs(el, top, pw, H, fade); } else if !tab.is_custom() { self.hide_notifs(H); }
        if tab.is_custom() { generic = self.layout_custom(el, top, pw, H, fade); } else { self.hide_custom(H); }
        if tab == AppId::Calendar { generic = self.layout_cal(el, top, pw, H, fade); } else { self.hide_cal(H); }
        if !generic { self.hide_generic(H); }
    }

    fn layout_ask(&mut self, el: f64, top: f64, pw: f64, H: f64, a: f64) {
        let s = self.s();
        let m = 18.0 * s;
        let tab = self.tab;
        let hh = 30.0 * s;
        let icon = 22.0 * s;
        let btn = 20.0 * s;
        let gap = 12.0 * s;
        let ix = el + m;
        place(&self.ask.icon, ix, top + (hh - icon) / 2.0, icon, icon, H, a);
        let send_x = el + pw - m - btn;
        let mic_x = send_x - gap - btn;
        let cam_x = mic_x - gap - btn;
        let fx = ix + icon + 10.0 * s;
        let fw = cam_x - 10.0 * s - fx;
        unsafe {
            let want = 15.0 * s;
            if self.ask.field.font().map(|f| (f.pointSize() - want).abs() > 0.1).unwrap_or(true) {
                self.ask.field.setFont(Some(&NSFont::systemFontOfSize_weight(want, NSFontWeightMedium)));
            }
        }
        place(&self.ask.field, fx, top + (hh - 22.0 * s) / 2.0, fw.max(60.0), 22.0 * s, H, a);
        let attach = self.cam_lit();
        let ready = !self.field_text().trim().is_empty() || self.will_attach();
        let accent = srgb(tab.accent());
        if self.cache[0] != attach as i8 {
            self.cache[0] = attach as i8;
            let c = if attach { accent.clone() } else { unsafe { NSColor::colorWithWhite_alpha(0.42, 1.0) } };
            unsafe { self.ask.cam.setContentTintColor(Some(&c)); }
            set_symbol(&self.ask.cam, if attach { "camera.viewfinder" } else { "camera.metering.none" });
        }
        if self.cache[1] != ready as i8 {
            self.cache[1] = ready as i8;
            let c = if ready { accent } else { unsafe { NSColor::colorWithWhite_alpha(0.32, 1.0) } };
            unsafe { self.ask.sendb.setContentTintColor(Some(&c)); }
        }
        let by = top + (hh - btn) / 2.0;
        place(&self.ask.cam, cam_x, by, btn, btn, H, if tab.takes_images() { a } else { 0.0 });
        place(&self.ask.mic, mic_x, by, btn, btn, H, a);
        place(&self.ask.sendb, send_x, by, btn, btn, H, a);

        let hint = match &self.notice {
            Some((n, _)) => n.clone(),
            None => {
                let mut h = if tab.takes_images() { format!("{}  ·  {}", if attach { "Screen attached" } else if self.will_attach() { "Empty: sends your screen" } else { "Text only" }, ask::send_target_hint(tab)) } else { ask::send_target_hint(tab).to_string() };
                if tab == AppId::Claude && self.five >= 0.0 {
                    h.push_str(&format!("  ·  5-hour {:.0}%", self.five * 100.0));
                    if self.week >= 0.0 { h.push_str(&format!(" · week {:.0}%", self.week * 100.0)); }
                }
                h
            }
        };
        self.ask.hint.set_size(11.0 * s);
        self.ask.hint.set(&hint);
        place(&self.ask.hint.v, fx, top + hh + 6.0 * s, pw - (fx - el) - m, 15.0 * s, H, a * 0.9);
        if a > 0.5 {
            let pad = 6.0 * s;
            let hb = |x: f64| rect(x - pad, by - pad, btn + 2.0 * pad, btn + 2.0 * pad);
            if tab.takes_images() { self.hits.push((hb(cam_x), Hit::Cam)); }
            self.hits.push((hb(mic_x), Hit::Mic));
            self.hits.push((hb(send_x), Hit::Send));
            self.hits.push((rect(fx, top - 4.0, fw, hh + 8.0), Hit::Field));
        }
    }

    /// `keep_field`: the custom app's panel is using the field and send button (don't toggle them every frame).
    fn hide_ai(&self, H: f64, keep_field: bool) {
        for v in [&*self.ask.icon as &NSView, &self.ask.cam, &self.ask.mic, &self.ask.hint.v] { place(v, 0.0, 0.0, 1.0, 1.0, H, 0.0); }
        if !keep_field { for v in [&*self.ask.field as &NSView, &self.ask.sendb] { place(v, 0.0, 0.0, 1.0, 1.0, H, 0.0); } }
    }
    fn hide_custom(&self, H: f64) {
        place(&self.custom_icon, 0.0, 0.0, 1.0, 1.0, H, 0.0);
        for r in &self.crows { for v in [&*r.icon as &NSView, &r.when.v, &r.title.v, &r.body.v] { place(v, 0.0, 0.0, 1.0, 1.0, H, 0.0); } }
        for b in &self.cbtns { place(&b.bg, 0.0, 0.0, 1.0, 1.0, H, 0.0); place(&b.label.v, 0.0, 0.0, 1.0, 1.0, H, 0.0); }
    }
    fn hide_music(&self, H: f64) {
        let m = &self.music;
        for v in [&*m.glow as &NSView, &m.art_bg, &m.shuffle, &m.repeat, &m.play_bg, &*m.art, &m.art_empty, &m.title.v, &m.artist.v, &m.prev, &m.play, &m.next, &m.track, &m.fill, &m.t_el.v, &m.t_rem.v, &m.src] { place(v, 0.0, 0.0, 1.0, 1.0, H, 0.0); }
        for b in &m.eq { place(b, 0.0, 0.0, 1.0, 1.0, H, 0.0); }
        for b in &m.open_btns { place(&b.bg, 0.0, 0.0, 1.0, 1.0, H, 0.0); place(&b.label.v, 0.0, 0.0, 1.0, 1.0, H, 0.0); }
    }
    fn hide_notifs(&self, H: f64) {
        for r in &self.notif_rows { for v in [&*r.icon as &NSView, &r.head.v, &r.when.v, &r.title.v, &r.body.v] { place(v, 0.0, 0.0, 1.0, 1.0, H, 0.0); } }
    }
    fn hide_cal(&self, H: f64) {
        for r in &self.cal_rows { for v in [&*r.bar as &NSView, &r.title.v, &r.sub.v, &r.when.v] { place(v, 0.0, 0.0, 1.0, 1.0, H, 0.0); } }
    }
    fn hide_generic(&self, H: f64) {
        for v in [&*self.empty.v as &NSView, &self.empty_sub.v, &self.action.bg, &self.action.label.v] { place(v, 0.0, 0.0, 1.0, 1.0, H, 0.0); }
    }

    /// Empty / permission state: title, subtitle and an optional pill button on the right.
    fn layout_empty(&mut self, el: f64, top: f64, pw: f64, H: f64, a: f64, title: &str, sub: &str, button: Option<&str>) {
        let s = self.s();
        let m = 18.0 * s;
        self.empty.set_size(13.0 * s);
        self.empty.set(title);
        self.empty_sub.set_size(11.5 * s);
        self.empty_sub.set(sub);
        let bw = if button.is_some() { 140.0 * s } else { 0.0 };
        let tw = pw - 2.0 * m - bw - 12.0 * s;
        let y = top + 6.0 * s;
        place(&self.empty.v, el + m, y, tw, 18.0 * s, H, a);
        place(&self.empty_sub.v, el + m, y + 20.0 * s, tw, 16.0 * s, H, a * 0.9);
        match button {
            Some(b) => {
                self.action.label.set_size(12.0 * s);
                self.action.label.set(b);
                let bh = 28.0 * s;
                let (bx, by) = (el + pw - m - bw, y + 4.0 * s);
                unsafe { if (self.action.bg.cornerRadius() - bh / 2.0).abs() > 0.1 { self.action.bg.setCornerRadius(bh / 2.0); } }
                let hov = self.hover_hit == Some(Hit::Action);
                place(&self.action.bg, bx, by, bw, bh, H, a * if hov { 1.0 } else { 0.75 });
                place(&self.action.label.v, bx, by + (bh - 16.0 * s) / 2.0, bw, 16.0 * s, H, a);
                if a > 0.5 { self.hits.push((rect(bx, by, bw, bh), Hit::Action)); }
            }
            None => { place(&self.action.bg, 0.0, 0.0, 1.0, 1.0, H, 0.0); place(&self.action.label.v, 0.0, 0.0, 1.0, 1.0, H, 0.0); }
        }
    }

    /// Now Playing, on one grid:
    ///   | art |  title ………………………………  [shuffle prev (PLAY) next repeat] |
    ///   |     |  artist ……………………………                                       |
    ///   |     |  0:42 ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━ -2:10        |
    /// Left column edge = art's left; text column edge = title/time left; right edge = margin.
    /// Title row tops the art, the progress row bottoms it; the card has equal padding all round.
    fn layout_music(&mut self, el: f64, top: f64, pw: f64, H: f64, a: f64) {
        let s = self.s();
        let m = 18.0 * s;
        let st = self.media.state().clone();
        let has = st.source != media::Source::None;
        let art = MUSIC_ART * s;
        let ay = top + MUSIC_PAD_TOP * s;
        let show_art = has && self.art_img.is_some();
        let right = el + pw - m;

        // card behind the content: 10 pt padding on every side of the art/text block
        let pad = 10.0 * s;
        let gr = 18.0 * s * self.settings.layout.corner_k();
        unsafe {
            if let Some(l) = self.music.glow.layer() { if (l.cornerRadius() - gr).abs() > 0.1 { l.setCornerRadius(gr); } }
            let want = 12.0 * s;
            if let Some(l) = self.music.art.layer() { if (l.cornerRadius() - want).abs() > 0.1 { l.setCornerRadius(want); } }
            if (self.music.art_bg.cornerRadius() - want).abs() > 0.1 { self.music.art_bg.setCornerRadius(want); }
        }
        place(&self.music.glow, el + m - pad, ay - pad, pw - 2.0 * m + 2.0 * pad, art + 2.0 * pad, H, if show_art { a * 0.26 } else { 0.0 });

        // art (or placeholder tile) with the player's badge inside its corner
        place(&self.music.art, el + m, ay, art, art, H, if show_art { a } else { 0.0 });
        place(&self.music.art_bg, el + m, ay, art, art, H, if show_art { 0.0 } else { a });
        place(&self.music.art_empty, el + m + art * 0.3, ay + art * 0.3, art * 0.4, art * 0.4, H, if show_art { 0.0 } else { a * 0.6 });
        if has && a > 0.5 { self.hits.push((rect(el + m, ay, art, art), Hit::Art)); }
        let sb = 16.0 * s;
        let (src_bundle, src_key) = match st.source {
            media::Source::Spotify => (Some("com.spotify.client"), 2), media::Source::Music => (Some("com.apple.Music"), 1), media::Source::None => (None, 0),
        };
        if self.cache[4] != src_key {
            self.cache[4] = src_key;
            let img = src_bundle.and_then(|b| self.icon_for_bundle(b));
            unsafe { self.music.src.setImage(img.as_deref()); }
        }
        place(&self.music.src, el + m + art - sb - 4.0 * s, ay + art - sb - 4.0 * s, sb, sb, H, if src_bundle.is_some() { a } else { 0.0 });
        for b in &self.music.eq { place(b, 0.0, 0.0, 1.0, 1.0, H, 0.0); }
        if self.mbars_on { for b in &self.music.eq { stop_bounce(b); } self.mbars_on = false; }

        // controls block, right-aligned, centred on the title+artist pair
        let cx = el + m + art + 14.0 * s;
        let (sm, md, big, gap) = (15.0 * s, 18.0 * s, 30.0 * s, 13.0 * s);
        let ctl_w = 2.0 * sm + 2.0 * md + big + 4.0 * gap;
        let text_mid = ay + 20.0 * s;
        let x0 = right - ctl_w;
        let xs = [x0, x0 + sm + gap, x0 + sm + md + 2.0 * gap, x0 + sm + md + big + 3.0 * gap, x0 + sm + 2.0 * md + big + 4.0 * gap];

        // title / artist: from the text column to just before the controls
        let tw = (if has { x0 - 14.0 * s } else { right }) - cx;
        self.music.title.set_size(15.0 * s);
        self.music.artist.set_size(12.5 * s);
        self.music.title.set(if has { &st.title } else { "Nothing playing" });
        let sub = if !has { "Pick something to play".to_string() }
            else if album_is_title(&st.album, &st.title) { st.artist.clone() }
            else { format!("{} · {}", st.artist, st.album) };
        self.music.artist.set(&sub);
        place(&self.music.title.v, cx, ay + 1.0 * s, tw, 20.0 * s, H, a);
        place(&self.music.artist.v, cx, ay + 22.0 * s, tw, 17.0 * s, H, a * 0.85);

        if self.cache[2] != st.playing as i8 {
            self.cache[2] = st.playing as i8;
            set_symbol(&self.music.play, if st.playing { "pause.fill" } else { "play.fill" });
        }
        let key = (st.shuffle as i64) | ((st.repeat as i64) << 1) | ((st.modes_known as i64) << 3) | ((self.art_version as i64) << 4);
        if key != self.music_key {
            self.music_key = key;
            let on = srgb(self.music_tint);
            let off = white(0.5);
            unsafe {
                self.music.shuffle.setContentTintColor(Some(if st.shuffle { &on } else { &off }));
                self.music.repeat.setContentTintColor(Some(if st.repeat > 0 { &on } else { &off }));
            }
            set_symbol(&self.music.repeat, if st.repeat == 2 { "repeat.1" } else { "repeat" });
        }
        let ctl = if has { a } else { 0.0 };
        let modes = if has && st.modes_known { a } else { 0.0 };
        place(&self.music.shuffle, xs[0], text_mid - sm / 2.0, sm, sm, H, modes);
        place(&self.music.prev, xs[1], text_mid - md * 0.36, md, md * 0.72, H, ctl);
        let hov_play = self.hover_hit == Some(Hit::PlayPause);
        unsafe { if (self.music.play_bg.cornerRadius() - big / 2.0).abs() > 0.1 { self.music.play_bg.setCornerRadius(big / 2.0); } }
        place(&self.music.play_bg, xs[2], text_mid - big / 2.0, big, big, H, ctl * if hov_play { 1.0 } else { 0.92 });
        let pi = big * 0.42;
        place(&self.music.play, xs[2] + (big - pi) / 2.0 + if st.playing { 0.0 } else { 1.0 * s }, text_mid - pi / 2.0, pi, pi, H, ctl);
        place(&self.music.next, xs[3], text_mid - md * 0.36, md, md * 0.72, H, ctl);
        place(&self.music.repeat, xs[4], text_mid - sm / 2.0, sm, sm, H, modes);
        if has && a > 0.5 {
            let hp = 6.0 * s;
            let hb = |x: f64, w: f64| rect(x - hp, text_mid - w / 2.0 - hp, w + 2.0 * hp, w + 2.0 * hp);
            if st.modes_known { self.hits.push((hb(xs[0], sm), Hit::Shuffle)); self.hits.push((hb(xs[4], sm), Hit::Repeat)); }
            self.hits.push((hb(xs[1], md), Hit::Prev));
            self.hits.push((rect(xs[2], text_mid - big / 2.0, big, big), Hit::PlayPause));
            self.hits.push((hb(xs[3], md), Hit::Next));
        }

        // bottom row (bottoms the art): progress with inline times, or the open-a-player buttons
        let row_c = ay + art - 8.0 * s;
        let mut bx = cx;
        for i in 0..self.music.open_btns.len() {
            let label = self.players.get(i).map(|p| p.0);
            let b = &mut self.music.open_btns[i];
            match (label, has) {
                (Some(label), false) => {
                    let bh = 26.0 * s;
                    let bw = (label.chars().count() as f64 * 7.0 + 28.0) * s;
                    let by = ay + art - bh;
                    let hov = self.hover_hit == Some(Hit::OpenPlayer(i));
                    b.label.set_size(12.0 * s);
                    b.label.set(label);
                    unsafe { if (b.bg.cornerRadius() - bh / 2.0).abs() > 0.1 { b.bg.setCornerRadius(bh / 2.0); } }
                    place(&b.bg, bx, by, bw, bh, H, a * if hov { 1.0 } else { 0.75 });
                    place(&b.label.v, bx, by + (bh - 16.0 * s) / 2.0, bw, 16.0 * s, H, a);
                    if a > 0.5 { self.hits.push((rect(bx, by, bw, bh), Hit::OpenPlayer(i))); }
                    bx += bw + 8.0 * s;
                }
                _ => { place(&b.bg, 0.0, 0.0, 1.0, 1.0, H, 0.0); place(&b.label.v, 0.0, 0.0, 1.0, 1.0, H, 0.0); }
            }
        }
        let tl = 34.0 * s;
        let dur = st.duration;
        let pos = (if st.playing { st.position + (now_unix() - st.position_at) } else { st.position }).clamp(0.0, dur.max(0.0));
        let frac = if dur > 0.0 { pos / dur } else { 0.0 };
        self.music.t_el.set_size(10.5 * s);
        self.music.t_rem.set_size(10.5 * s);
        self.music.t_el.set(&mmss(pos));
        self.music.t_rem.set(&if dur > 0.0 { format!("-{}", mmss(dur - pos)) } else { String::new() });
        let show_p = has && dur > 0.0;
        let pa = if show_p { a } else { 0.0 };
        let th = if self.hover_hit == Some(Hit::Seek) { 6.0 * s } else { 4.0 * s };
        let bar_x = cx + tl + 6.0 * s;
        let bar_w = right - cx - 2.0 * (tl + 6.0 * s);
        place(&self.music.t_el.v, cx, row_c - 7.0 * s, tl, 14.0 * s, H, pa * 0.75);
        place(&self.music.t_rem.v, right - tl, row_c - 7.0 * s, tl, 14.0 * s, H, pa * 0.75);
        unsafe { for b in [&self.music.track, &self.music.fill] { if (b.cornerRadius() - th / 2.0).abs() > 0.1 { b.setCornerRadius(th / 2.0); } } }
        place(&self.music.track, bar_x, row_c - th / 2.0, bar_w, th, H, pa);
        place(&self.music.fill, bar_x, row_c - th / 2.0, (bar_w * frac).max(th), th, H, pa);
        if show_p && a > 0.5 { self.hits.push((rect(bar_x, row_c - 9.0 * s, bar_w, 18.0 * s), Hit::Seek)); }
    }

    /// Returns true if it used the shared empty/permission views.
    fn layout_notifs(&mut self, el: f64, top: f64, pw: f64, H: f64, a: f64) -> bool {
        let s = self.s();
        let m = 18.0 * s;
        match self.notifs.access() {
            notifs::Access::Ok => {}
            notifs::Access::NeedsFullDiskAccess => {
                self.hide_notifs(H);
                self.layout_empty(el, top, pw, H, a, "Notifications need Full Disk Access", "Turn on Dynamic Island there, then come back.", Some("Grant Access…"));
                return true;
            }
            notifs::Access::Off => {
                self.hide_notifs(H);
                self.layout_empty(el, top, pw, H, a, "Starting…", "", None);
                return true;
            }
            notifs::Access::Unavailable => {
                self.hide_notifs(H);
                self.layout_empty(el, top, pw, H, a, "Notifications aren't available", "This version of macOS doesn't expose them.", None);
                return true;
            }
        }
        let recent: Vec<notifs::Notif> = self.notifs.recent().iter().take(self.list_rows()).cloned().collect();
        if recent.is_empty() {
            self.hide_notifs(H);
            self.layout_empty(el, top, pw, H, a, "You're all caught up", "New notifications drop down from the notch.", None);
            return true;
        }
        let row_h = 50.0 * s;
        let ic = 30.0 * s;
        for i in 0..NOTIF_ROWS {
            let y = top + i as f64 * row_h;
            let n = recent.get(i);
            let ra = if n.is_some() { a } else { 0.0 };
            if let Some(n) = n {
                let img = self.icon_for_bundle(&n.bundle);
                let r = &mut self.notif_rows[i];
                unsafe { r.icon.setImage(img.as_deref()); }
                r.head.set(if n.app_name.is_empty() { &n.bundle } else { &n.app_name });
                r.when.set(&ago(n.date));
                let title = if n.subtitle.is_empty() { n.title.clone() } else { format!("{} · {}", n.title, n.subtitle) };
                r.title.set(&title);
                r.body.set(&n.body.replace('\n', " "));
                r.head.set_size(10.5 * s);
                r.when.set_size(10.5 * s);
                r.title.set_size(13.0 * s);
                r.body.set_size(12.0 * s);
            }
            let r = &self.notif_rows[i];
            place(&r.icon, el + m, y + 7.0 * s, ic, ic, H, ra);
            let tx = el + m + ic + 12.0 * s;
            let tw = el + pw - m - tx;
            place(&r.head.v, tx, y + 1.0 * s, tw - 50.0 * s, 14.0 * s, H, ra * 0.7);
            place(&r.when.v, el + pw - m - 48.0 * s, y + 1.0 * s, 48.0 * s, 14.0 * s, H, ra * 0.6);
            place(&r.title.v, tx, y + 15.0 * s, tw, 17.0 * s, H, ra);
            place(&r.body.v, tx, y + 32.0 * s, tw, 16.0 * s, H, ra * 0.75);
            if n.is_some() && a > 0.5 { self.hits.push((rect(el + m - 8.0 * s, y - 3.0 * s, pw - 2.0 * m + 16.0 * s, row_h - 2.0 * s), Hit::Notif(i))); }
        }
        false
    }

    /// A custom app's panel: header (icon, name, status, up to 3 pills), the field, then rows.
    /// Returns true (it uses the shared title/subtitle views).
    fn layout_custom(&mut self, el: f64, top: f64, pw: f64, H: f64, a: f64) -> bool {
        let s = self.s();
        let m = 18.0 * s;
        let tab = self.tab;
        let v = self.custom_view();
        if self.sel.map(|i| i >= v.rows.len()).unwrap_or(false) { self.sel = None; }
        let ic = 36.0 * s;
        place(&self.custom_icon, el + m, top + 2.0 * s, ic, ic, H, a);

        // pills, right to left
        place(&self.action.bg, 0.0, 0.0, 1.0, 1.0, H, 0.0);
        place(&self.action.label.v, 0.0, 0.0, 1.0, 1.0, H, 0.0);
        let bh = 26.0 * s;
        let by = top + (40.0 * s - bh) / 2.0;
        let mut right = el + pw - m;
        for i in (0..3).rev() {
            match v.buttons.get(i) {
                Some((label, _)) => {
                    let bw = ((label.chars().count() as f64 * 7.0 + 26.0).max(52.0)) * s;
                    let bx = right - bw;
                    let hov = self.hover_hit == Some(Hit::CBtn(i));
                    let b = &mut self.cbtns[i];
                    b.label.set_size(12.0 * s);
                    b.label.set(label);
                    unsafe { if (b.bg.cornerRadius() - bh / 2.0).abs() > 0.1 { b.bg.setCornerRadius(bh / 2.0); } }
                    place(&b.bg, bx, by, bw, bh, H, a * if hov { 1.0 } else { 0.75 });
                    place(&b.label.v, bx, by + (bh - 16.0 * s) / 2.0, bw, 16.0 * s, H, a);
                    if a > 0.5 { self.hits.push((rect(bx, by, bw, bh), Hit::CBtn(i))); }
                    right = bx - 6.0 * s;
                }
                None => { let b = &self.cbtns[i]; place(&b.bg, 0.0, 0.0, 1.0, 1.0, H, 0.0); place(&b.label.v, 0.0, 0.0, 1.0, 1.0, H, 0.0); }
            }
        }
        let tx = el + m + ic + 12.0 * s;
        let tw = (right - 4.0 * s - tx).max(60.0);
        self.empty.set_size(14.0 * s);
        self.empty.set(tab.title());
        self.empty_sub.set_size(11.5 * s);
        self.empty_sub.set(&v.status);
        place(&self.empty.v, tx, top + 3.0 * s, tw, 18.0 * s, H, a);
        place(&self.empty_sub.v, tx, top + 22.0 * s, tw, 16.0 * s, H, a * 0.8);

        let mut y = top + 40.0 * s;
        if v.field != FieldMode::None {
            let btn = 20.0 * s;
            let fw = pw - 2.0 * m - btn - 10.0 * s;
            unsafe {
                let want = 14.0 * s;
                if self.ask.field.font().map(|f| (f.pointSize() - want).abs() > 0.1).unwrap_or(true) {
                    self.ask.field.setFont(Some(&NSFont::systemFontOfSize_weight(want, NSFontWeightMedium)));
                }
                if self.cph != v.placeholder { self.cph = v.placeholder.clone(); self.ask.field.setPlaceholderString(Some(&ns(&v.placeholder))); }
            }
            place(&self.ask.field, el + m, y + 4.0 * s, fw, 22.0 * s, H, a);
            let ready = !self.field_text().trim().is_empty();
            if self.cache[1] != ready as i8 {
                self.cache[1] = ready as i8;
                let c = if ready { srgb(tab.accent()) } else { unsafe { NSColor::colorWithWhite_alpha(0.32, 1.0) } };
                unsafe { self.ask.sendb.setContentTintColor(Some(&c)); }
            }
            let sx = el + pw - m - btn;
            place(&self.ask.sendb, sx, y + 5.0 * s, btn, btn, H, a);
            if a > 0.5 {
                self.hits.push((rect(el + m, y, fw, 30.0 * s), Hit::Field));
                self.hits.push((rect(sx - 6.0 * s, y - 1.0 * s, btn + 12.0 * s, btn + 12.0 * s), Hit::Send));
            }
            y += 36.0 * s;
        }

        // rows (icon, title, detail on the right, subtitle)
        let row_h = 38.0 * s;
        let nic = 24.0 * s;
        for i in 0..CROWS {
            let ry = y + i as f64 * row_h;
            let row = v.rows.get(i);
            let ra = if row.is_some() { a } else { 0.0 };
            if let Some(r) = row {
                let k = r.icon.key();
                if self.cicon[i] != k {
                    let iv = &self.crows[i].icon;
                    match &r.icon {
                        RowIcon::App => set_app_icon(iv, tab),
                        RowIcon::File(p) => unsafe { iv.setContentTintColor(None); iv.setImage(Some(&NSWorkspace::sharedWorkspace().iconForFile(&ns(p)))); },
                        RowIcon::Bundle(b) => { let img = self.icon_for_bundle(b); let iv = &self.crows[i].icon; unsafe { iv.setContentTintColor(None); iv.setImage(img.as_deref()); } }
                        RowIcon::Symbol(n) => unsafe { iv.setContentTintColor(Some(&white(0.85))); set_symbol(iv, n); },
                    }
                    self.cicon[i] = k;
                }
                let c = &mut self.crows[i];
                c.title.set(&r.title);
                c.body.set(&r.sub);
                c.when.set(&r.detail);
                c.title.set_size(12.5 * s);
                c.body.set_size(11.5 * s);
                c.when.set_size(10.5 * s);
            } else { self.cicon[i].clear(); }
            let c = &self.crows[i];
            let note = matches!(row.map(|r| &r.act), Some(RowAct::Note));
            let has_sub = row.map(|r| !r.sub.is_empty()).unwrap_or(false);
            let rx = el + m + nic + 10.0 * s;
            let rw = el + pw - m - rx;
            place(&c.icon, el + m, ry + 6.0 * s, nic, nic, H, ra * if note { 0.5 } else { 1.0 });
            place(&c.title.v, rx, ry + if has_sub { 3.0 * s } else { 10.0 * s }, rw - 50.0 * s, 16.0 * s, H, ra * if note { 0.6 } else { 1.0 });
            place(&c.when.v, el + pw - m - 48.0 * s, ry + if has_sub { 4.0 * s } else { 11.0 * s }, 48.0 * s, 14.0 * s, H, ra * 0.6);
            place(&c.body.v, rx, ry + 19.0 * s, rw, 15.0 * s, H, if has_sub { ra * 0.75 } else { 0.0 });
            if row.is_some() && !note && a > 0.5 { self.hits.push((rect(el + m - 8.0 * s, ry - 1.0 * s, pw - 2.0 * m + 16.0 * s, row_h - 2.0 * s), Hit::CRow(i))); }
        }
        true
    }

    /// Returns true if it used the shared empty/permission views.
    fn layout_cal(&mut self, el: f64, top: f64, pw: f64, H: f64, a: f64) -> bool {
        let s = self.s();
        let m = 18.0 * s;
        match self.cal.access() {
            calendar::Access::Ok => {}
            calendar::Access::Denied => {
                self.hide_cal(H);
                self.layout_empty(el, top, pw, H, a, "Calendar access is off", "Allow Dynamic Island in Privacy & Security.", Some("Open Settings…"));
                return true;
            }
            _ => {
                self.hide_cal(H);
                self.layout_empty(el, top, pw, H, a, "See what's next", "Your upcoming events, right in the notch.", Some("Allow Calendar"));
                return true;
            }
        }
        let events: Vec<calendar::Event> = self.cal.upcoming().iter().take(self.list_rows()).cloned().collect();
        if events.is_empty() {
            self.hide_cal(H);
            self.layout_empty(el, top, pw, H, a, "Nothing coming up", "Your calendar is clear until the end of tomorrow.", None);
            return true;
        }
        let row_h = 42.0 * s;
        let now = now_unix();
        for i in 0..CAL_ROWS {
            let y = top + i as f64 * row_h;
            let e = events.get(i);
            let ra = if e.is_some() { a } else { 0.0 };
            if let Some(e) = e {
                let tf = |t: f64| unsafe { self.time_fmt.stringFromDate(&date(t)).to_string() };
                let today = unsafe { NSCalendar::currentCalendar().isDateInToday(&date(e.start)) };
                let when = if e.all_day { if today { "Today".to_string() } else { "Tomorrow".into() } }
                    else if e.start <= now && e.end > now { "Now".into() }
                    else if e.start - now < 3600.0 { format!("in {} min", ((e.start - now) / 60.0).ceil().max(1.0) as i64) }
                    else { tf(e.start) };
                let day = if today { String::new() } else { unsafe { format!("{} · ", self.day_fmt.stringFromDate(&date(e.start))) } };
                let range = if e.all_day { "All day".to_string() } else { format!("{} – {}", tf(e.start), tf(e.end)) };
                let sub = if e.location.is_empty() { format!("{day}{range}") } else { format!("{day}{range} · {}", e.location) };
                let soon = !e.all_day && e.start - now < 900.0 && e.end > now;
                let color = e.calendar_color;
                let title = e.title.clone();
                let r = &mut self.cal_rows[i];
                r.title.set(&title);
                r.sub.set(&sub);
                r.when.set(&when);
                r.title.set_size(13.0 * s);
                r.sub.set_size(11.0 * s);
                r.when.set_size(11.5 * s);
                if soon { r.when.tint(3.0, &srgb(AppId::Calendar.accent())); } else { r.when.tint(2.0, &white(0.55)); }
                unsafe { r.bar.setFillColor(&srgb(color)); }
            }
            let r = &self.cal_rows[i];
            let ww = 80.0 * s;
            let tx = el + m + 14.0 * s;
            let tw = pw - 2.0 * m - 14.0 * s - ww;
            place(&r.bar, el + m, y + 6.0 * s, 4.0 * s, 30.0 * s, H, ra);
            place(&r.title.v, tx, y + 4.0 * s, tw, 17.0 * s, H, ra);
            place(&r.sub.v, tx, y + 22.0 * s, tw, 15.0 * s, H, ra * 0.7);
            place(&r.when.v, el + pw - m - ww, y + 12.0 * s, ww, 16.0 * s, H, ra);
            if e.is_some() && a > 0.5 { self.hits.push((rect(el + m - 8.0 * s, y, pw - 2.0 * m + 16.0 * s, row_h - 2.0 * s), Hit::Cal(i))); }
        }
        false
    }

    /// One soft highlight behind whatever button or row the pointer is over.
    fn layout_hover(&self, H: f64) {
        let hh = self.hover_hit.or_else(|| if self.tab.is_custom() { self.sel.map(Hit::CRow) } else { None });
        let target = hh.filter(|h| !matches!(h, Hit::Field | Hit::Seek | Hit::Tab(_) | Hit::Gear | Hit::Action | Hit::CBtn(_) | Hit::Art | Hit::Badge | Hit::PlayPause | Hit::OpenPlayer(_)))
            .and_then(|h| self.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r));
        match target {
            Some(r) if self.vis_open > 0.9 => {
                let rad = (r.size.height / 2.0).min(12.0 * self.s());
                unsafe { if (self.hover_box.cornerRadius() - rad).abs() > 0.1 { self.hover_box.setCornerRadius(rad); } }
                place(&self.hover_box, r.origin.x, r.origin.y, r.size.width, r.size.height, H, 1.0);
            }
            _ => place(&self.hover_box, 0.0, 0.0, 1.0, 1.0, H, 0.0),
        }
    }

    fn layout_compact(&mut self, W: f64, H: f64) {
        let vis = self.vis_compact;
        let (nh, wing) = (self.nh, self.wing());
        let cw = self.nw + 2.0 * wing;
        let cl = (W - cw) / 2.0;
        let live = match self.layout { Layout::Compact(l) => Some(l), _ => None };
        let ic = nh - 12.0;
        let rs = nh * 0.5;
        let rx = cl + cw - wing / 2.0 - rs / 2.0;
        let lx = cl + (wing - ic) / 2.0;
        let sending = live == Some(Live::Send);
        let working = sending && (self.job.is_some() || self.pending_shot.is_some() || self.shot_rx.is_some());
        let warn = self.notice.is_some() as i8;

        {
            let c = &self.compact;
            place(&c.icon, lx, 6.0, ic, ic, H, if sending { vis } else { 0.0 });
            place(&c.art, lx, 6.0, ic, ic, H, if live == Some(Live::Music) { vis } else { 0.0 });
            place(&c.dot, lx + ic / 2.0 - 4.0, nh / 2.0 - 4.0, 8.0, 8.0, H, if live == Some(Live::Calendar) { vis } else { 0.0 });
            let upd = live == Some(Live::Update);
            if upd || self.vis_prompt <= 0.01 { place(&self.upd.icon, lx, 6.0, ic, ic, H, if upd { vis } else { 0.0 }); }
            if sending && self.cache[3] != warn {
                if warn == 1 {
                    set_symbol(&c.done, "exclamationmark.circle.fill");
                    unsafe { c.done.setContentTintColor(Some(&NSColor::systemOrangeColor())); }
                } else {
                    set_symbol(&c.done, "checkmark.circle.fill");
                    unsafe { c.done.setContentTintColor(Some(&NSColor::systemGreenColor())); }
                }
            }
            let upd_busy = if live == Some(Live::Update) { self.update_busy() } else { None };
            if working || upd_busy == Some(-1.0) { c.ring.set_spin((self.start.elapsed().as_secs_f64() * 300.0) % 360.0); }
            else if let Some(f) = upd_busy { c.ring.set_spin(-1.0); c.ring.set_pct(f.max(0.02)); }
            place(&c.ring, rx, (nh - rs) / 2.0, rs, rs, H, if working || upd_busy.is_some() { vis } else { 0.0 });
            let tucked = live == Some(Live::Update) && upd_busy.is_none();
            place(&self.upd.tuck, rx, (nh - rs) / 2.0, rs, rs, H, if tucked { vis } else { 0.0 });
            place(&c.done, rx, (nh - rs) / 2.0, rs, rs, H, if sending && !working { vis } else { 0.0 });

            // equalizer bars (Core Animation does the bouncing)
            let show_bars = live == Some(Live::Music) && vis > 0.01;
            let (bw, bgap) = (3.0, 2.5);
            let bh = (nh * 0.42).round();
            let total = BARS as f64 * bw + (BARS - 1) as f64 * bgap;
            let bx0 = cl + cw - wing / 2.0 - total / 2.0;
            for (i, b) in c.bars.iter().enumerate() {
                place(b, bx0 + i as f64 * (bw + bgap), (nh - bh) / 2.0, bw, bh, H, if show_bars { vis } else { 0.0 });
            }
            if show_bars != self.bars_on {
                for (i, b) in c.bars.iter().enumerate() { if show_bars { start_bounce(b, i); } else { stop_bounce(b); } }
            }
            self.bars_on = show_bars;
        }
        if sending { self.cache[3] = warn; }

        // calendar countdown
        let cal_txt = self.cal_live.as_ref().map(|e| {
            let m = ((e.start - now_unix()) / 60.0).ceil();
            if m <= 0.0 { "now".to_string() } else { format!("{}m", m as i64) }
        });
        if let Some(e) = &self.cal_live { unsafe { self.compact.dot.setFillColor(&srgb(e.calendar_color)); } }
        let t = &mut self.compact.text;
        t.set(cal_txt.as_deref().unwrap_or(""));
        place(&t.v, cl + cw - wing, (nh - 16.0) / 2.0, wing - 8.0, 16.0, H, if live == Some(Live::Calendar) { vis } else { 0.0 });
    }

    fn layout_banner(&mut self, W: f64, H: f64, p: f64) {
        let s = self.s();
        let a = self.vis_banner * smooth(0.5, 1.0, p);
        let (bw, _, _) = self.size_of(Layout::Banner);
        let el = (W - bw) / 2.0;
        let m = 18.0 * s;
        let top = self.nh + 8.0 * s;
        let ic = 36.0 * s;
        if let Some((n, _)) = &self.banner {
            let head = if n.app_name.is_empty() { n.bundle.clone() } else { n.app_name.clone() };
            let title = if n.title.is_empty() { head.clone() } else { n.title.clone() };
            let body = n.body.replace('\n', " ");
            self.banner_v.head.set(&head);
            self.banner_v.title.set(&title);
            self.banner_v.body.set(&body);
        }
        self.banner_v.head.set_size(10.5 * s);
        self.banner_v.title.set_size(13.5 * s);
        self.banner_v.body.set_size(12.0 * s);
        let b = &self.banner_v;
        place(&b.icon, el + m, top + 4.0 * s, ic, ic, H, a);
        let tx = el + m + ic + 12.0 * s;
        let tw = el + bw - m - tx;
        place(&b.head.v, tx, top, tw, 14.0 * s, H, a * 0.65);
        place(&b.title.v, tx, top + 14.0 * s, tw, 18.0 * s, H, a);
        place(&b.body.v, tx, top + 32.0 * s, tw, 16.0 * s, H, a * 0.8);
        if a > 0.5 { self.hits.push((rect(el, 0.0, bw, H), Hit::Banner)); }
    }

    fn layout_prompt(&mut self, W: f64, H: f64, p: f64) {
        let s = self.s();
        let a = self.vis_prompt * smooth(0.5, 1.0, p);
        let (bw, _, _) = self.size_of(Layout::Prompt);
        let el = (W - bw) / 2.0;
        let m = 18.0 * s;
        let top = self.nh + 9.0 * s;
        let ic = 36.0 * s;
        let (skip_w, go_w, bh) = (62.0 * s, 78.0 * s, 28.0 * s);
        let go_x = el + bw - m - go_w;
        let skip_x = go_x - 8.0 * s - skip_w;
        let by = top + (ic - bh) / 2.0;
        self.upd.title.set_size(13.5 * s);
        self.upd.sub.set_size(11.5 * s);
        self.upd.skip.set_size(12.0 * s);
        self.upd.go.set_size(12.0 * s);
        let u = &self.upd;
        // the icon is shared with the compact badge state; only claim it while the prompt shows
        if a > 0.01 { place(&u.icon, el + m, top, ic, ic, H, a); }
        let tx = el + m + ic + 12.0 * s;
        let tw = skip_x - 10.0 * s - tx;
        place(&u.title.v, tx, top + 1.0 * s, tw, 18.0 * s, H, a);
        place(&u.sub.v, tx, top + 19.0 * s, tw, 16.0 * s, H, a * 0.8);
        let hs = self.hover_hit == Some(Hit::Skip);
        let hg = self.hover_hit == Some(Hit::Update);
        for (bg, r) in [(&u.skip_bg, bh / 2.0), (&u.go_bg, bh / 2.0)] { unsafe { if (bg.cornerRadius() - r).abs() > 0.1 { bg.setCornerRadius(r); } } }
        place(&u.skip_bg, skip_x, by, skip_w, bh, H, a * if hs { 1.0 } else { 0.7 });
        place(&u.skip.v, skip_x, by + (bh - 16.0 * s) / 2.0, skip_w, 16.0 * s, H, a);
        place(&u.go_bg, go_x, by, go_w, bh, H, a * if hg { 1.0 } else { 0.88 });
        place(&u.go.v, go_x, by + (bh - 16.0 * s) / 2.0, go_w, 16.0 * s, H, a);
        if a > 0.5 {
            self.hits.push((rect(skip_x, by, skip_w, bh), Hit::Skip));
            self.hits.push((rect(go_x, by, go_w, bh), Hit::Update));
        }
    }

    fn on_click(&mut self, lx: f64, ly: f64) {
        let hit = self.hits.iter().find(|(r, _)| in_rect(r, lx, ly)).map(|(_, h)| *h);
        if !self.open {
            if hit == Some(Hit::Banner) {
                if let Some((n, _)) = self.banner.take() { notifs::Notifs::open(&n); self.notifs.dismiss(n.id); return; }
            }
            match hit {
                Some(Hit::Update) => { self.start_update(); return; }
                Some(Hit::Skip) => { self.updater.skip(); self.prompt_at = None; self.prompt_tucked = false; self.tap(); return; }
                _ => {}
            }
            if self.layout == Layout::Prompt { return; } // a click on the prompt's text does nothing
            if self.layout == Layout::Compact(Live::Update) && self.update_busy().is_none() {
                self.prompt_tucked = false; self.prompt_at = Some(Instant::now()); self.bump.v += 1.2; return;
            }
            self.bump.v += 1.6;
            self.open_panel();
            return;
        }
        match hit {
            Some(Hit::Tab(t)) => { if t != self.tab { self.set_tab(t, true); self.tap(); } }
            Some(Hit::Gear) => { self.close_panel(); self.open_settings(); }
            Some(Hit::Cam) => {
                // toggle what the user sees, once: a double click must not switch it straight back
                if self.cam_at.map(|t| t.elapsed() > Duration::from_millis(350)).unwrap_or(true) {
                    self.screen_override = Some(!self.cam_lit());
                    self.cam_at = Some(Instant::now());
                }
                self.want_focus = true;
            }
            Some(Hit::Mic) => unsafe {
                let _ = self.panel.makeFirstResponder(Some(&self.ask.field));
                NSApplication::sharedApplication(self.mtm).sendAction_to_from(sel!(startDictation:), None, None);
            },
            Some(Hit::Send) => self.submit(),
            Some(Hit::Prev) => self.media.command(media::Cmd::Previous),
            Some(Hit::Next) => self.media.command(media::Cmd::Next),
            Some(Hit::PlayPause) => {
                if self.media.state().source == media::Source::None {
                    let _ = std::process::Command::new("open").args(["-b", "com.apple.Music"]).spawn();
                    self.close_panel();
                } else { self.media.command(media::Cmd::PlayPause); }
            }
            Some(Hit::Seek) => {
                if let Some((r, _)) = self.hits.iter().find(|(_, h)| *h == Hit::Seek) {
                    let f = ((lx - r.origin.x) / r.size.width).clamp(0.0, 1.0);
                    let d = self.media.state().duration;
                    if d > 0.0 { self.media.command(media::Cmd::Seek(f * d)); }
                }
            }
            Some(Hit::Shuffle) => self.media.command(media::Cmd::Shuffle),
            Some(Hit::Repeat) => self.media.command(media::Cmd::Repeat),
            Some(Hit::OpenPlayer(i)) => {
                if let Some(&(_, b)) = self.players.get(i) {
                    let b = b.to_string();
                    std::thread::spawn(move || { let _ = std::process::Command::new("/usr/bin/open").args(["-b", &b]).status(); });
                    self.close_panel();
                }
            }
            Some(Hit::Art) => { if self.media.state().source != media::Source::None { self.media.open_player(); self.close_panel(); } }
            Some(Hit::Notif(i)) => {
                if let Some(n) = self.notifs.recent().get(i).cloned() { notifs::Notifs::open(&n); self.notifs.dismiss(n.id); self.close_panel(); }
            }
            Some(Hit::Cal(_)) => { calendar::Calendar::open_app(); self.close_panel(); }
            Some(Hit::CRow(i)) => self.activate_row(i),
            Some(Hit::CBtn(i)) => self.custom_button(i),
            Some(Hit::Action) => {
                if self.enabled.is_empty() { self.close_panel(); self.open_settings(); }
                else {
                    match self.tab {
                        t if t.is_custom() => { apps::open_app(t); self.close_panel(); }
                        AppId::Notifications => { notifs::Notifs::open_access_settings(); self.close_panel(); }
                        AppId::Calendar => {
                            if self.cal.access() == calendar::Access::Denied { open_calendar_privacy(); self.close_panel(); }
                            else { self.cal.request_access(); }
                        }
                        _ => {}
                    }
                }
            }
            Some(Hit::Badge) => { self.start_update(); self.close_panel(); }
            Some(Hit::Banner) | Some(Hit::Field) | Some(Hit::Skip) | Some(Hit::Update) | None => {}
        }
        // a click pins apps set to "close when I click elsewhere"; the others still close when you move away
        if self.open { self.pinned = self.sticky(); }
    }

    // ---------------- app library ----------------
    fn added_keys(&self) -> std::collections::HashSet<String> { self.settings.apps.iter().map(|a| a.0.key().to_string()).collect() }

    fn open_library(&mut self) {
        let added = self.added_keys();
        match &mut self.library {
            Some(l) => l.show(self.mtm, added),
            None => {
                let mut l = library::LibraryWindow::new(self.mtm, self.pacer.waker(), added.clone());
                l.show(self.mtm, added);
                self.library = Some(l);
            }
        }
        self.dock_shown = true;
    }

    /// Apps picked in the library: append them (on), save, and refresh the island and Settings.
    fn add_apps(&mut self, reqs: Vec<library::AddReq>) {
        let mut any = false;
        for r in reqs {
            // ChatGPT / Perplexity / Sabine come from the library under their built-in keys
            let id = match AppId::LIBRARY_BUILTINS.iter().find(|a| a.key() == r.key) {
                Some(b) => *b,
                None => apps::intern(&r.key, &r.name, r.bundle.as_deref(), r.url, r.action, r.accent),
            };
            any |= self.settings.add_app(id);
        }
        if any {
            self.settings.save();
            self.refresh_enabled();
            let (mtm, settings) = (self.mtm, self.settings.clone());
            if let Some(w) = &mut self.settings_win { w.rebuild(mtm, &self.target, &settings); }
        }
        let keys = self.added_keys();
        if let Some(l) = &self.library { l.set_added(keys); }
    }

    // ---------------- settings ----------------
    fn open_settings(&mut self) {
        if self.settings_win.is_none() {
            self.settings_win = Some(settings::SettingsWindow::new(self.mtm, &self.target, &self.settings));
        }
        if let Some(w) = &self.settings_win {
            w.set_update_status(&self.updater.status_line(), self.update_pending());
            w.show(self.mtm);
            self.dock_shown = true;
        }
    }

    fn handle_settings(&mut self, actions: Vec<isize>) {
        let Some(win) = &self.settings_win else { return };
        let old = self.settings.clone();
        let mut working = self.settings.clone();
        let mut install = false;
        let mut add_lib = false;
        for tag in actions {
            if win.apply_action(tag, &mut working) { continue; }
            match tag {
                settings::TAG_QUIT => { settings::cleanup_socket(); unsafe { NSApplication::sharedApplication(self.mtm).terminate(None); } }
                settings::TAG_UNINSTALL => {
                    if settings::confirm_uninstall(self.mtm) {
                        settings::uninstall();
                        unsafe { NSApplication::sharedApplication(self.mtm).terminate(None); }
                    }
                    return;
                }
                settings::TAG_NOTIF_ACCESS => notifs::Notifs::open_access_settings(),
                settings::TAG_CHECK_UPDATES => self.updater.check_now(),
                settings::TAG_ADD_APPS => add_lib = true,
                settings::TAG_LAYOUT_RESET => { working.expanded_scale = settings::DEFAULT_SCALE; working.layout = settings::LayoutPrefs::default(); win.show_layout(&working); }
                settings::TAG_INSTALL_UPDATE => install = true,
                settings::TAG_CAL_ACCESS => {
                    if self.cal.access() == calendar::Access::NotAsked { self.cal.request_access(); } else { open_calendar_privacy(); }
                }
                _ => {}
            }
        }
        let new = win.read(&working);
        if new.login != old.login { settings::set_login_item(new.login); }
        let apps_changed = new.apps != old.apps;
        let changed = new.expanded_scale != old.expanded_scale || new.auto_send != old.auto_send || new.smart_screen != old.smart_screen
            || new.haptics != old.haptics || new.login != old.login || apps_changed
            || new.music_live != old.music_live || new.notif_banners != old.notif_banners || new.sticky != old.sticky
            || new.layout != old.layout;
        // (the sensitivities are left out: previewing it open would get in the way of trying it)
        let layout_changed = new.expanded_scale != old.expanded_scale
            || new.layout != settings::LayoutPrefs { hover: new.layout.hover, leave: new.layout.leave, ..old.layout };
        let only_size = changed && new.expanded_scale != old.expanded_scale && new.layout == old.layout && { let mut a = new.clone(); a.expanded_scale = old.expanded_scale; a.apps == old.apps && a.auto_send == old.auto_send && a.smart_screen == old.smart_screen && a.haptics == old.haptics && a.login == old.login && a.music_live == old.music_live && a.notif_banners == old.notif_banners };
        self.settings = new;
        // the size slider fires continuously while dragging: save once it settles
        if only_size { self.save_at = Some(Instant::now() + Duration::from_millis(400)); } else if changed { self.settings.save(); }
        if apps_changed {
            self.refresh_enabled();
            // the Closing card lists only enabled apps, in order: rebuild it in place
            let (mtm, settings) = (self.mtm, self.settings.clone());
            if let Some(w) = &mut self.settings_win { w.rebuild(mtm, &self.target, &settings); }
            let keys = self.added_keys();
            if let Some(l) = &self.library { l.set_added(keys); }
        }
        if layout_changed { self.preview_layout(); }
        if install { self.start_update(); }
        if add_lib { self.open_library(); }
        if let Some(w) = &self.settings_win { w.update_labels(&self.settings); }
    }
}

const HISTORY_MAX: usize = 40;

fn history_path() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Application Support/DynamicIsland/history.json")
}
fn load_history() -> Vec<String> {
    std::fs::read_to_string(history_path()).ok()
        .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok()).unwrap_or_default()
}
fn save_history(h: &[String]) {
    let p = history_path();
    if let Some(d) = p.parent() { let _ = std::fs::create_dir_all(d); }
    let _ = std::fs::write(p, serde_json::to_string(h).unwrap_or_default());
}

fn open_calendar_privacy() {
    let _ = std::process::Command::new("open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars").spawn();
}

// ============================================================================
// main
// ============================================================================

fn main() {
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("-psn")).collect();
    // Only a plain launch (you opening the app) may show Settings. Anything else (old Claude Code
    // hooks, login item, stray arguments) must never pop the panel.
    let user_launch = args.is_empty();
    if args.iter().any(|a| a == "hook" || a == "notify") { return; } // leftovers from older versions

    if UnixStream::connect(SOCK).is_ok() {
        if user_launch { send(&serde_json::json!({"kind": "settings"})); }
        return;
    }
    let _ = std::fs::remove_file(SOCK);
    let listener = match UnixListener::bind(SOCK) { Ok(l) => l, Err(e) => { eprintln!("socket: {e}"); return; } };

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let pacer_h = pacer::handle(mtm);
    PACER.with(|p| *p.borrow_mut() = Some(pacer_h.clone()));
    let settings = Settings::load();
    let (stx, srx) = channel();
    spawn_socket(listener, stx, pacer_h.waker());
    let (chat_tx, chat_rx) = channel();

    // ---- notch geometry ----
    let mut chosen = NSScreen::mainScreen(mtm).expect("screen");
    for s in NSScreen::screens(mtm).iter() {
        if unsafe { s.safeAreaInsets() }.top > 0.0 { chosen = s.clone(); break; }
    }
    let sf = chosen.frame();
    let nh = unsafe { chosen.safeAreaInsets() }.top.max(32.0);
    let (l, r) = unsafe { (chosen.auxiliaryTopLeftArea(), chosen.auxiliaryTopRightArea()) };
    let nw = if l.size.width > 0.0 && r.size.width > 0.0 { sf.size.width - l.size.width - r.size.width } else { 190.0 };

    let panel = ask::KeyPanel::new(mtm, rect(0.0, 0.0, nw, nh), NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel);
    unsafe {
        panel.setReleasedWhenClosed(false);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setLevel(1000);
        panel.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::IgnoresCycle);
        panel.setMovable(false);
        panel.setIgnoresMouseEvents(true);
    }
    let content = panel.contentView().unwrap();

    let black = NSColor::blackColor();
    let wht = NSColor::whiteColor();
    let grey = unsafe { NSColor::colorWithWhite_alpha(0.6, 1.0) };
    let green = unsafe { NSColor::systemGreenColor() };
    let (regular, medium, semibold) = unsafe { (NSFontWeightRegular, NSFontWeightMedium, NSFontWeightSemibold) };

    let shape = pill(mtm, &black, 9.0);
    unsafe { shape.setHidden(false); content.addSubview(&shape); }

    // tabs + ears
    let tab_sel = pill(mtm, &white(0.13), 9.0);
    let hover_box = pill(mtm, &white(0.08), 10.0);
    let tabs: Vec<(AppId, Retained<NSImageView>)> = AppId::BUILTIN.iter().map(|&a| { let iv = image_view(mtm); set_app_icon(&iv, a); (a, iv) }).collect();
    let custom_icon = image_view(mtm);
    let gear = symbol_view(mtm, "gearshape.fill", &wht);
    let ring_v = ring::UsageRing::new(mtm);

    // ask bar
    let field = unsafe {
        let f = NSTextField::textFieldWithString(&ns(""), mtm);
        f.setBezeled(false);
        f.setBordered(false);
        f.setDrawsBackground(false);
        f.setFocusRingType(NSFocusRingType::None);
        f.setTextColor(Some(&wht));
        f.setFont(Some(&NSFont::systemFontOfSize_weight(15.0, medium)));
        f.setPlaceholderString(Some(&ns("Ask Claude…")));
        f.setHidden(true);
        f
    };
    let ask_v = AskViews {
        icon: image_view(mtm), field,
        cam: symbol_view(mtm, "camera.viewfinder", &grey),
        mic: symbol_view(mtm, "mic.fill", &wht),
        sendb: symbol_view(mtm, "arrow.up.circle.fill", &grey),
        hint: Label::new(mtm, 11.0, regular, &grey),
    };

    // now playing
    let music_v = MusicViews {
        glow: { let g = rounded_image(mtm, 22.0); g },
        art_bg: pill(mtm, &white(0.08), 14.0),
        shuffle: symbol_view(mtm, "shuffle", &white(0.5)),
        repeat: symbol_view(mtm, "repeat", &white(0.5)),
        play_bg: pill(mtm, &wht, 18.0),
        eq: (0..4).map(|_| { let b = bar_view(mtm); set_layer_color(&b, &wht); b }).collect(),
        open_btns: (0..2).map(|_| { let b = ActionBtn { bg: pill(mtm, &white(0.16), 14.0), label: Label::new(mtm, 12.0, semibold, &wht) }; b.label.align(NSTextAlignment::Center); b }).collect(),
        art: rounded_image(mtm, 12.0),
        art_empty: symbol_view(mtm, "music.note", &grey),
        title: Label::new(mtm, 14.0, semibold, &wht),
        artist: Label::new(mtm, 12.0, regular, &grey),
        prev: symbol_view(mtm, "backward.fill", &wht),
        play: symbol_view(mtm, "play.fill", &NSColor::blackColor()),
        next: symbol_view(mtm, "forward.fill", &wht),
        track: pill(mtm, &white(0.18), 2.0),
        fill: pill(mtm, &white(0.85), 2.0),
        t_el: Label::new(mtm, 10.5, medium, &grey),
        t_rem: Label::new(mtm, 10.5, medium, &grey),
        src: image_view(mtm),
    };
    music_v.t_rem.align(NSTextAlignment::Right);

    let notif_rows: Vec<NotifRow> = (0..NOTIF_ROWS).map(|_| NotifRow {
        icon: image_view(mtm),
        head: Label::new(mtm, 10.5, medium, &grey),
        when: { let l = Label::new(mtm, 10.5, regular, &grey); l.align(NSTextAlignment::Right); l },
        title: Label::new(mtm, 13.0, semibold, &wht),
        body: Label::new(mtm, 12.0, regular, &white(0.75)),
    }).collect();
    let cal_rows: Vec<CalRow> = (0..CAL_ROWS).map(|_| CalRow {
        bar: pill(mtm, &wht, 2.0),
        title: Label::new(mtm, 13.0, semibold, &wht),
        sub: Label::new(mtm, 11.0, regular, &grey),
        when: { let l = Label::new(mtm, 11.5, semibold, &grey); l.align(NSTextAlignment::Right); l },
    }).collect();
    let crows: Vec<NotifRow> = (0..CROWS).map(|_| {
        let icon = image_view(mtm);
        unsafe { icon.setContentTintColor(Some(&white(0.85))); }
        NotifRow {
            icon,
            head: Label::new(mtm, 10.5, medium, &grey),
            when: { let l = Label::new(mtm, 10.5, regular, &grey); l.align(NSTextAlignment::Right); l },
            title: Label::new(mtm, 12.5, semibold, &wht),
            body: Label::new(mtm, 11.5, regular, &white(0.75)),
        }
    }).collect();
    let cbtns: Vec<ActionBtn> = (0..3).map(|_| {
        let b = ActionBtn { bg: pill(mtm, &white(0.16), 14.0), label: Label::new(mtm, 12.0, semibold, &wht) };
        b.label.align(NSTextAlignment::Center);
        b
    }).collect();
    let empty = Label::new(mtm, 13.0, semibold, &wht);
    let empty_sub = Label::new(mtm, 11.5, regular, &grey);
    let action = ActionBtn { bg: pill(mtm, &white(0.16), 14.0), label: Label::new(mtm, 12.0, semibold, &wht) };
    action.label.align(NSTextAlignment::Center);

    let compact_v = CompactViews {
        icon: image_view(mtm),
        art: rounded_image(mtm, 6.0),
        ring: ring::UsageRing::new(mtm),
        done: symbol_view(mtm, "checkmark.circle.fill", &green),
        bars: (0..BARS).map(|_| { let b = bar_view(mtm); set_layer_color(&b, &wht); b }).collect(),
        text: { let l = Label::new(mtm, 12.0, semibold, &srgb(AppId::Calendar.accent())); l.align(NSTextAlignment::Right); l },
        dot: pill(mtm, &srgb(AppId::Calendar.accent()), 4.0),
    };
    set_app_icon(&compact_v.icon, AppId::Claude);
    let banner_v = BannerViews {
        icon: image_view(mtm),
        title: Label::new(mtm, 13.5, semibold, &wht),
        body: Label::new(mtm, 12.0, regular, &white(0.8)),
        head: Label::new(mtm, 10.5, medium, &grey),
    };

    let app_icon = unsafe { NSApplication::sharedApplication(mtm).applicationIconImage() };
    let upd_v = UpdateViews {
        icon: { let iv = image_view(mtm); unsafe { iv.setImage(app_icon.as_deref()); } iv },
        title: Label::new(mtm, 13.5, semibold, &wht),
        sub: Label::new(mtm, 11.5, regular, &grey),
        skip_bg: pill(mtm, &white(0.14), 14.0),
        skip: { let l = Label::new(mtm, 12.0, semibold, &white(0.85)); l.align(NSTextAlignment::Center); l },
        go_bg: pill(mtm, &srgb(UPDATE_BLUE), 14.0),
        go: { let l = Label::new(mtm, 12.0, semibold, &wht); l.align(NSTextAlignment::Center); l },
        badge: symbol_view(mtm, "arrow.down.circle.fill", &srgb(UPDATE_BLUE)),
        badge_ring: ring::UsageRing::new(mtm),
        tuck: symbol_view(mtm, "arrow.down.circle.fill", &srgb(UPDATE_BLUE)),
    };
    let mut upd_v = upd_v;
    upd_v.skip.set("Skip");
    upd_v.go.set("Update");

    // z-order: highlights first, then content
    unsafe {
        let mut views: Vec<&NSView> = vec![&tab_sel, &hover_box, &gear, &ring_v, &custom_icon];
        for (_, v) in &tabs { views.push(v); }
        views.extend([&*ask_v.icon as &NSView, &ask_v.field, &ask_v.cam, &ask_v.mic, &ask_v.sendb, &ask_v.hint.v]);
        views.extend([&*music_v.glow as &NSView, &music_v.art_bg, &music_v.shuffle, &music_v.repeat, &music_v.play_bg]);
        for b in &music_v.eq { views.push(b); }
        for b in &music_v.open_btns { views.push(&b.bg); views.push(&b.label.v); }
        views.extend([&*music_v.art as &NSView, &music_v.art_empty, &music_v.title.v, &music_v.artist.v, &music_v.prev, &music_v.play,
            &music_v.next, &music_v.track, &music_v.fill, &music_v.t_el.v, &music_v.t_rem.v, &music_v.src]);
        for r in &notif_rows { views.extend([&*r.icon as &NSView, &r.head.v, &r.when.v, &r.title.v, &r.body.v]); }
        for r in &cal_rows { views.extend([&*r.bar as &NSView, &r.title.v, &r.sub.v, &r.when.v]); }
        for r in &crows { views.extend([&*r.icon as &NSView, &r.when.v, &r.title.v, &r.body.v]); }
        for b in &cbtns { views.extend([&*b.bg as &NSView, &b.label.v]); }
        views.extend([&*empty.v as &NSView, &empty_sub.v, &action.bg, &action.label.v]);
        views.extend([&*compact_v.icon as &NSView, &compact_v.art, &compact_v.ring, &compact_v.done, &compact_v.text.v, &compact_v.dot]);
        for b in &compact_v.bars { views.push(b); }
        views.extend([&*banner_v.icon as &NSView, &banner_v.title.v, &banner_v.body.v, &banner_v.head.v]);
        views.extend([&*upd_v.skip_bg as &NSView, &upd_v.go_bg, &upd_v.icon, &upd_v.title.v, &upd_v.sub.v, &upd_v.skip.v, &upd_v.go.v,
            &upd_v.badge, &upd_v.badge_ring, &upd_v.tuck]);
        for v in views { v.setHidden(true); content.addSubview(v); }
        panel.orderFrontRegardless();
    }
    pacer_h.attach_view(&content);

    let time_fmt = unsafe { let f = NSDateFormatter::new(); f.setLocalizedDateFormatFromTemplate(&ns("jmm")); f };
    let day_fmt = unsafe { let f = NSDateFormatter::new(); f.setLocalizedDateFormatFromTemplate(&ns("EEE")); f };
    let key_code = Rc::new(Cell::new(0u8));
    let (five, week) = (settings.last_five, settings.last_week);
    let first_tab = AppId::from_key(&settings.last_app).unwrap_or(AppId::Claude);

    let island = Rc::new(RefCell::new(Island {
        mtm, settings, haptics: haptics_init(), target: ActionTarget::new(mtm), settings_rx: srx,
        settings_win: None, library: None, custom_icon, custom_installed: false,
        pk: packs::Packs::new(pacer_h.waker()), pk_active: None, field_was: false, crows, cbtns, cview: RefCell::new(None), sel: None, cph: String::new(), cicon: vec![String::new(); CROWS], dock_shown: false, pacer: pacer_h.clone(),
        media: media::Media::new(pacer_h.waker()), notifs: notifs::Notifs::new(pacer_h.waker()), cal: calendar::Calendar::new(pacer_h.waker()),
        panel, shape, screen: sf, nw, nh,
        w: Spring { x: nw, v: 0.0 }, h: Spring { x: nh, v: 0.0 }, r: Spring { x: 9.0, v: 0.0 }, bump: Spring { x: 0.0, v: 0.0 },
        layout: Layout::Idle, vis_open: 0.0, vis_compact: 0.0, vis_banner: 0.0, hits: Vec::new(), hover_hit: None,
        last_tick: Instant::now(), start: Instant::now(), last_shape: (-1.0, -1.0, -1.0, -1.0), cache: [-1; 5],
        tab: first_tab, tab_in: 1.0, tab_x: Spring { x: 0.0, v: 0.0 }, tabs, tab_sel, hover_box, gear, ring: ring_v, enabled: Vec::new(),
        ask: ask_v, music: music_v, notif_rows, cal_rows, empty, empty_sub, action, compact: compact_v, banner_v,
        icon_cache: HashMap::new(), art_version: 0, art_img: None, bars_on: false,
        music_tint: (1.0, 1.0, 1.0), music_key: -1, mbars_on: false,
        players: [("Open Music", "com.apple.Music"), ("Open Spotify", "com.spotify.client")].into_iter().filter(|p| has_app(p.1)).collect(),
        open: false, pinned: false, want_focus: false, focus_since: None, history: load_history(), hist_pos: None, hover_in: None, hover_hold: false, hover_out: None,
        key_code: key_code.clone(), prev_app: None, preview_until: None, screen_override: None, cam_at: None,
        send_target: AppId::Claude, pending_shot: None, shot_rx: None, job: None, sent_at: None, notice: None,
        banner: None, cal_live: None,
        updater: updater::Updater::new(pacer_h.waker()), upd: upd_v, vis_prompt: 0.0, prompt_at: None, prompt_tucked: false, save_at: None,
        chat_tx, chat_rx, last_ping: None, ping_at: Some(Instant::now() + Duration::from_secs(2)), five, week,
        time_fmt, day_fmt,
    }));
    {
        let mut i = island.borrow_mut();
        i.refresh_enabled();
        let t = i.tab;
        i.set_tab(t, false);
    }

    // keys while the panel is open: Return sends, Esc closes, Tab / ⌘1-9 / arrows switch apps, Space plays/pauses
    let isl_k = island.clone();
    let pacer_k = pacer_h.clone();
    let kc = key_code.clone();
    let key_block = RcBlock::new(move |e: NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { e.as_ref() };
        let mode = match isl_k.try_borrow() { Ok(i) => if !i.open { 0 } else if i.tab_field() { 1 } else { 2 }, Err(_) => 0 };
        if mode == 0 { return e.as_ptr(); }
        let code = unsafe { ev.keyCode() };
        let flags = unsafe { ev.modifierFlags() };
        let shift = flags.contains(NSEventModifierFlags::Shift);
        let cmd = flags.contains(NSEventModifierFlags::Command);
        const DIGITS: [u16; 9] = [18, 19, 20, 21, 23, 22, 26, 28, 25];
        let out = if (code == 36 || code == 76) && !shift && mode == 1 { 1 }
            else if code == 53 { 2 }
            else if mode == 1 && code == 126 { 6 }
            else if mode == 1 && code == 125 { 7 }
            else if code == 48 { if shift { 4 } else { 3 } }
            else if cmd && DIGITS.contains(&code) { 10 + DIGITS.iter().position(|d| *d == code).unwrap() as u8 }
            else if mode == 2 && code == 124 { 3 }
            else if mode == 2 && code == 123 { 4 }
            else if mode == 2 && code == 49 { 5 }
            else { 0 };
        pacer_k.wake_now(); // typing also changes the camera / send state
        if out != 0 { kc.set(out); return std::ptr::null_mut(); }
        e.as_ptr()
    });
    let _key_monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &key_block) };

    // frames: driven by the pacer (display-synced while moving, nothing at all while idle)
    let isl = island.clone();
    pacer::start(&pacer_h, move || match isl.try_borrow_mut() { Ok(mut i) => i.tick(), Err(_) => Wants::Frame });

    app.run();
}
