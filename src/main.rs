#![allow(unused_unsafe, deprecated, non_snake_case, non_upper_case_globals, dead_code, clippy::all)]
//! Dynamic Island for the MacBook notch — a Claude chat that lives in your notch.
//!
//! Click the notch, type (or dictate) a question. If the question is about your screen,
//! a screenshot goes with it. Claude's answer streams into the island; a little wheel
//! shows your Claude usage. Powered by the Claude Code CLI with your own subscription.
//!
//!   notch-island               -> start (or open Settings if already running)
//!   notch-island --background  -> start without opening Settings (login item)

mod ask;
mod chat;
mod ring;
mod settings;

use std::cell::{Cell, RefCell};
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
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;

use chat::ChatEv;
use settings::Settings;

pub const SOCK: &str = "/tmp/notch-island.sock";
const ORANGE: (f64, f64, f64) = (0.851, 0.467, 0.341);

// ============================================================================
// Single instance + "open settings" messages
// ============================================================================

fn send(msg: &serde_json::Value) -> bool {
    match UnixStream::connect(SOCK) {
        Ok(mut s) => { let _ = s.set_write_timeout(Some(Duration::from_millis(300))); writeln!(s, "{}", msg).is_ok() }
        Err(_) => false,
    }
}

fn spawn_socket(listener: UnixListener, tx: Sender<()>) {
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                for line in BufReader::new(stream).lines().flatten() {
                    if line.contains("\"settings\"") { let _ = tx.send(()); }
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

thread_local! { static ACTIONS: RefCell<Vec<isize>> = RefCell::new(Vec::new()); }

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
fn lerp(a: f64, b: f64, t: f64) -> f64 { a + (b - a) * t }
fn smooth(e0: f64, e1: f64, x: f64) -> f64 { let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }
fn srgb(r: f64, g: f64, b: f64) -> Retained<NSColor> { unsafe { NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0) } }
fn ns(s: &str) -> Retained<NSString> { NSString::from_str(s) }
fn in_rect(r: &NSRect, x: f64, y: f64) -> bool { x >= r.origin.x && x <= r.origin.x + r.size.width && y >= r.origin.y && y <= r.origin.y + r.size.height }

struct Label { v: Retained<NSTextField>, text: String, size: f64, weight: f64 }

impl Label {
    fn new(mtm: MainThreadMarker, size: f64, weight: f64, color: &NSColor) -> Label {
        unsafe {
            let v = NSTextField::labelWithString(&ns(""), mtm);
            v.setTextColor(Some(color));
            v.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            let mut l = Label { v, text: String::new(), size: 0.0, weight };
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
}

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

fn pill(mtm: MainThreadMarker, color: &NSColor, radius: f64) -> Retained<NSBox> {
    unsafe {
        let b = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.0, 0.0, 10.0, 10.0));
        b.setBoxType(NSBoxType::Custom);
        b.setTitlePosition(NSTitlePosition::NoTitle);
        b.setBorderWidth(0.0);
        b.setFillColor(color);
        b.setCornerRadius(radius);
        b.setContentViewMargins(NSSize::new(0.0, 0.0));
        b
    }
}

fn image_view(mtm: MainThreadMarker) -> Retained<NSImageView> {
    unsafe {
        let iv = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(0.0, 0.0, 10.0, 10.0));
        iv.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        iv
    }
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
}

/// Light clean-up so markdown reads nicely as plain text.
fn tidy(s: &str) -> String {
    s.replace("**", "").replace("__", "").lines()
        .map(|l| { let t = l.trim_start(); if t.starts_with("#") { t.trim_start_matches('#').trim_start().to_string() } else { l.to_string() } })
        .collect::<Vec<_>>().join("\n")
}

// ============================================================================
// The island
// ============================================================================

#[derive(PartialEq, Clone, Copy)]
enum Layout { Idle, Compact, Open }

#[derive(Clone, Copy, PartialEq)]
enum Hit { Cam, Mic, Send, NewChat, Field, Settings }

struct Island {
    mtm: MainThreadMarker,
    settings: Settings,
    haptics: Option<Haptics>,
    target: Retained<ActionTarget>,
    settings_rx: Receiver<()>,
    settings_win: Option<settings::SettingsWindow>,
    dock_shown: bool,

    panel: Retained<ask::KeyPanel>,
    shape: Retained<NSBox>,
    screen: NSRect,
    nw: f64,
    nh: f64,
    w: Spring, h: Spring, r: Spring, bump: Spring,
    layout: Layout,
    vis_open: f64,
    vis_compact: f64,
    hits: Vec<(NSRect, Hit)>,
    mouse_was_down: bool,
    right_was_down: bool,
    last_tick: Instant,
    start: Instant,
    frame_n: u64,
    vis_cache: (i8, i8, i8),
    last_shape: (f64, f64, f64, f64),

    // open panel
    icon: Retained<NSImageView>,
    field: Retained<NSTextField>,
    cam: Retained<NSImageView>,
    mic: Retained<NSImageView>,
    sendb: Retained<NSImageView>,
    newchat: Retained<NSImageView>,
    gear: Retained<NSImageView>,
    ring: Retained<ring::UsageRing>,
    hint: Label,
    question: Label,
    status: Label,
    usage: Label,
    scroll: Retained<NSScrollView>,
    text: Retained<NSTextView>,
    // compact
    c_icon: Retained<NSImageView>,
    c_ring: Retained<ring::UsageRing>,
    c_done: Retained<NSImageView>,

    // chat state
    open: bool,
    pinned: bool,
    want_focus: bool,
    hover_in: Option<Instant>,
    hover_out: Option<Instant>,
    key_flag: Rc<Cell<bool>>,
    key_code: Rc<Cell<u8>>,
    prev_app: Option<Retained<NSRunningApplication>>,
    screen_override: Option<bool>,
    runner: chat::Runner,
    chat_tx: Sender<(u64, ChatEv)>,
    chat_rx: Receiver<(u64, ChatEv)>,
    session: Option<String>,
    last_activity: Instant,
    running: bool,
    unseen: bool,
    q_text: String,
    answer: String,
    shown_answer: String,
    status_text: String,
    pending_shot: Option<(Instant, String)>,
    shot_rx: Option<(std::sync::mpsc::Receiver<bool>, String, String, Instant)>,
    job: Option<ask::SendJob>,
    sent_at: Option<Instant>,
    notice: Option<(String, Instant)>,
    last_ping: Option<Instant>,
    ping_at: Option<Instant>,
    five: f64,
    week: f64,
    five_reset: f64,
    time_fmt: Retained<NSDateFormatter>,
}

impl Island {
    fn s(&self) -> f64 { self.settings.expanded_scale }
    fn wing(&self) -> f64 { self.nh + 8.0 }
    fn pw(&self) -> f64 { 460.0 * self.s() }
    fn header_top(&self) -> f64 { self.nh + 8.0 * self.s() }
    fn header_h(&self) -> f64 { 30.0 * self.s() }
    fn has_convo(&self) -> bool { !self.q_text.is_empty() }

    fn answer_h(&self) -> f64 {
        let s = self.s();
        if self.shown_answer.is_empty() { return 18.0 * s; }
        unsafe {
            let (Some(lm), Some(tc)) = (self.text.layoutManager(), self.text.textContainer()) else { return 60.0 };
            lm.ensureLayoutForTextContainer(&tc);
            let used = lm.usedRectForTextContainer(&tc).size.height;
            (used + 4.0).clamp(18.0 * s, 320.0 * s)
        }
    }

    fn open_h(&self) -> f64 {
        let s = self.s();
        let base = self.header_top() + self.header_h();
        if self.has_convo() {
            base + 10.0 * s + 16.0 * s + 6.0 * s + self.answer_h() + 8.0 * s + 14.0 * s + 12.0 * s
        } else {
            base + 6.0 * s + 15.0 * s + 12.0 * s
        }
    }

    fn size_of(&self, l: Layout) -> (f64, f64, f64) {
        match l {
            Layout::Idle => (self.nw, self.nh, 9.0),
            Layout::Compact => (self.nw + 2.0 * self.wing(), self.nh, self.nh / 2.0),
            Layout::Open => (self.pw(), self.open_h(), 28.0 * self.s()),
        }
    }

    fn frame_at(&self, w: f64, h: f64) -> NSRect {
        let s = self.screen;
        rect(px(s.origin.x + s.size.width / 2.0 - w / 2.0), px(s.origin.y + s.size.height - h), px(w), px(h))
    }

    fn tap(&self) { if self.settings.haptics { if let Some(h) = &self.haptics { h.tap(); } } }

    fn field_text(&self) -> String { unsafe { self.field.stringValue().to_string() } }

    fn will_attach(&self) -> bool {
        self.screen_override.unwrap_or_else(|| !self.settings.smart_screen || ask::wants_screen(&self.field_text()))
    }

    // ---------------- open / close ----------------
    /// Hover: slide out with the cursor ready in the text box; slides away when the mouse leaves.
    fn peek(&mut self) {
        if self.open { return; }
        if self.session.is_some() && self.last_activity.elapsed() > Duration::from_secs(1800) && !self.running {
            self.new_chat();
        }
        self.open = true;
        self.pinned = false;
        self.unseen = false;
        self.screen_override = None;
        unsafe { self.field.setStringValue(&ns("")); }
        self.focus_field();
    }

    /// Click: same as hover, but it stays open until Esc or a click elsewhere.
    fn open_panel(&mut self) {
        if !self.open { self.peek(); }
        self.pinned = true;
    }

    fn focus_field(&mut self) {
        self.key_flag.set(true);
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
        // hidden view — so focus it on the first frame it's visible (see apply_focus).
        self.want_focus = true;
    }

    fn apply_focus(&mut self) {
        if !self.open { self.want_focus = false; return; }
        unsafe {
            if self.field.isHidden() { return; }
            if !self.panel.isKeyWindow() { self.panel.makeKeyAndOrderFront(None); }
            let editing = self.field.currentEditor().is_some();
            if !editing { let _ = self.panel.makeFirstResponder(Some(&self.field)); }
            if let Some(ed) = self.field.currentEditor() {
                if let Ok(tv) = ed.downcast::<NSTextView>() { tv.setInsertionPointColor(Some(&NSColor::whiteColor())); }
                self.want_focus = false;
            }
        }
    }

    fn close_panel(&mut self) {
        if !self.open { return; }
        self.open = false;
        self.hover_in = None;
        self.hover_out = None;
        self.pinned = false;
        self.key_flag.set(false);
        unsafe {
            self.panel.setIgnoresMouseEvents(true);
            self.panel.makeFirstResponder(None);
            // give focus back without hiding the window (hiding + re-showing caused a one-frame jump)
            if let Some(a) = self.prev_app.take() { a.activateWithOptions(NSApplicationActivationOptions::empty()); }
        }
    }

    fn new_chat(&mut self) {
        self.runner.cancel();
        self.session = None;
        self.running = false;
        self.q_text.clear();
        self.answer.clear();
        self.status_text.clear();
        self.unseen = false;
    }

    // ---------------- sending ----------------
    fn submit(&mut self) {
        let text = self.field_text();
        let attach = self.will_attach();
        if text.trim().is_empty() && !attach { return; }
        unsafe { self.field.setStringValue(&ns("")); }
        self.screen_override = None;
        // close without handing focus back — we're about to switch to Claude anyway
        self.prev_app = None;
        self.close_panel();
        if attach {
            // ScreenCaptureKit leaves the island out of the picture; any permission prompt
            // belongs to us and stays up until answered — we wait for it (up to 2 min).
            self.pending_shot = Some((Instant::now() + Duration::from_millis(120), text));
        } else {
            self.job = Some(ask::SendJob::new(text, None, self.settings.auto_send));
        }
    }

    fn start_chat(&mut self, _text: String, _image: Option<String>) {}

    fn chat_rx_pending(&self) -> bool { false } // usage pings are drained on the next full frame

    fn drain_chat(&mut self) {
        let current = self.runner.current();
        while let Ok((gen, ev)) = self.chat_rx.try_recv() {
            let is_usage = matches!(ev, ChatEv::Usage { .. });
            if gen != current && !is_usage { continue; }
            match ev {
                ChatEv::Status(s) => if self.answer.is_empty() || s.starts_with("Looking") { self.status_text = s },
                ChatEv::Delta(d) => { self.answer.push_str(&d); self.status_text.clear(); }
                ChatEv::Session(id) => self.session = Some(id),
                ChatEv::Usage { five, week, five_reset } => {
                    if five >= 0.0 { self.five = five; }
                    if week >= 0.0 { self.week = week; }
                    if five_reset > 0.0 { self.five_reset = five_reset; }
                    if (self.settings.last_five - self.five).abs() > 0.001 || (self.settings.last_week - self.week).abs() > 0.001 {
                        self.settings.last_five = self.five;
                        self.settings.last_week = self.week;
                        self.settings.save();
                    }
                }
                ChatEv::Done => {
                    self.running = false;
                    self.status_text.clear();
                    self.last_activity = Instant::now();
                    if !self.open { self.unseen = true; }
                    self.tap();
                }
                ChatEv::Error(e) => {
                    self.running = false;
                    self.status_text.clear();
                    if !self.answer.is_empty() { self.answer.push_str("\n\n"); }
                    self.answer.push_str(&format!("⚠︎ {e}"));
                    if e.to_lowercase().contains("session") || e.to_lowercase().contains("resume") { self.session = None; }
                }
            }
        }
    }

    // ---------------- frame ----------------
    /// Nothing moving and nothing to show: no need to run the full frame 120 times a second.
    fn is_quiet(&self) -> bool {
        !self.open && self.layout == Layout::Idle && self.job.is_none() && self.pending_shot.is_none()
            && self.shot_rx.is_none() && self.notice.is_none() && self.sent_at.is_none() && !self.dock_shown
            && self.w.v == 0.0 && self.h.v == 0.0 && self.r.v == 0.0 && self.bump.v == 0.0
            && self.vis_open == 0.0 && self.vis_compact == 0.0 && self.key_code.get() == 0
    }

    fn tick(&mut self) {
        self.frame_n = self.frame_n.wrapping_add(1);
        // idle: check the mouse ~20x a second instead of 120 (keeps hover snappy, costs ~nothing)
        if self.is_quiet() && self.frame_n % 6 != 0 && self.hover_in.is_none() {
            let m = unsafe { NSEvent::mouseLocation() };
            let z = self.frame_at(self.nw, self.nh);
            let near = m.x >= z.origin.x - 2.0 && m.x <= z.origin.x + z.size.width + 2.0 && m.y >= z.origin.y - 2.0;
            let pressed = unsafe { NSEvent::pressedMouseButtons() } != 0;
            if !near && !pressed && ACTIONS.with(|a| a.borrow().is_empty()) && self.chat_rx_pending() == false {
                self.last_tick = Instant::now();
                return;
            }
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64().clamp(0.001, 0.05);
        self.last_tick = now;

        // settings
        let actions: Vec<isize> = ACTIONS.with(|a| a.borrow_mut().drain(..).collect());
        if !actions.is_empty() { self.handle_settings(actions); }
        while self.settings_rx.try_recv().is_ok() { self.open_settings(); }
        if self.dock_shown && self.settings_win.as_ref().map(|w| !w.is_visible()).unwrap_or(true) {
            self.handle_settings(vec![]);
            unsafe { NSApplication::sharedApplication(self.mtm).setActivationPolicy(NSApplicationActivationPolicy::Accessory); }
            self.dock_shown = false;
        }

        // keys from the panel
        match self.key_code.replace(0) { 1 => self.submit(), 2 => self.close_panel(), _ => {} }

        // pending screenshot
        if let Some((at, _)) = &self.pending_shot {
            if Instant::now() >= *at {
                let (_, text) = self.pending_shot.take().unwrap();
                let path = format!("/tmp/dynamic-island-{}.png", std::process::id());
                let rx = ask::capture_async(path.clone());
                self.shot_rx = Some((rx, text, path, Instant::now()));
            }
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
            if !ok {
                self.notice = Some(("Couldn't capture the screen — check Screen Recording for Dynamic Island. Sent as text.".into(), Instant::now()));
            }
            self.job = Some(ask::SendJob::new(text, if ok { Some(path) } else { None }, self.settings.auto_send));
        }

        self.drain_chat();

        if let Some(job) = &mut self.job {
            job.advance();
            if job.done() {
                if let Some(n) = job.notice.take() { self.notice = Some((n, Instant::now())); } else { self.sent_at = Some(Instant::now()); self.tap(); }
                self.job = None;
                self.ping_at = Some(Instant::now() + Duration::from_secs(25)); // usage after Claude has answered a bit
            }
        }
        if self.notice.as_ref().map(|(_, t)| t.elapsed() > Duration::from_secs(7)).unwrap_or(false) { self.notice = None; }
        if self.sent_at.map(|t| t.elapsed() > Duration::from_millis(1800)).unwrap_or(false) { self.sent_at = None; }
        let ping_due = self.ping_at.map(|t| Instant::now() >= t).unwrap_or(false)
            || (self.open && self.last_ping.map(|t| t.elapsed() > Duration::from_secs(240)).unwrap_or(true));
        if ping_due {
            self.ping_at = None;
            self.last_ping = Some(Instant::now());
            chat::ping_usage(self.chat_tx.clone());
        }

        // text view content
        if self.answer != self.shown_answer {
            self.shown_answer = self.answer.clone();
            unsafe {
                self.text.setString(&ns(&tidy(&self.shown_answer)));
                self.text.setTextColor(Some(&NSColor::whiteColor()));
                self.text.setFont(Some(&NSFont::systemFontOfSize(13.5 * self.s())));
                if self.running {
                    let len = self.text.string().length();
                    self.text.scrollRangeToVisible(NSRange::new(len, 0));
                }
            }
        }

        // hover: peek out, slide away when the mouse leaves (unless pinned by a click)
        {
            let mouse = unsafe { NSEvent::mouseLocation() };
            let (zw, zh, _) = self.size_of(if self.open { Layout::Open } else { self.layout });
            let z = self.frame_at(zw, zh);
            let pad = if self.open { 12.0 } else { 2.0 };
            let over = mouse.x >= z.origin.x - pad && mouse.x <= z.origin.x + z.size.width + pad
                && mouse.y >= z.origin.y - pad && mouse.y <= z.origin.y + z.size.height + 1.0;
            if over {
                self.hover_out = None;
                let since = *self.hover_in.get_or_insert(now);
                if !self.open && since.elapsed() > Duration::from_millis(130) { self.peek(); }
            } else {
                self.hover_in = None;
                if self.open && !self.pinned && !self.field_text().trim().is_empty() { self.pinned = true; }
                if self.open && !self.pinned {
                    let since = *self.hover_out.get_or_insert(now);
                    if since.elapsed() > Duration::from_millis(220) { self.close_panel(); }
                }
            }
        }

        self.layout = if self.open { Layout::Open }
            else if self.job.is_some() || self.pending_shot.is_some() || self.shot_rx.is_some() || self.sent_at.is_some() || self.notice.is_some() { Layout::Compact }
            else { Layout::Idle };

        let (tw, th, tr) = self.size_of(self.layout);
        let closing = th < self.h.x - 0.5;
        if closing {
            // content fades first (see vis_open below), then the shape tucks back with a soft bounce
            let delay = self.vis_open > 0.35;
            if !delay {
                self.w.step(tw, dt, 0.36, 0.74);
                self.h.step(th, dt, 0.34, 0.80);
                self.r.step(tr, dt, 0.34, 0.95);
            }
        } else {
            self.w.step(tw, dt, 0.42, 0.84);
            self.h.step(th, dt, 0.40, 0.88);
            self.r.step(tr, dt, 0.42, 1.0);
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
            let key = ((0.14 * self.vis_open.max(if self.layout == Layout::Open { smooth(0.3, 1.0, p) } else { 0.0 })) * 100.0).round() / 100.0;
            let shape_now = (W, H, (R * 2.0).round() / 2.0, key);
            if shape_now != self.last_shape {
                self.last_shape = shape_now;
                self.shape.setFrame(rect(0.0, 0.0, W, H + R));
                if (self.shape.cornerRadius() - R).abs() > 0.1 { self.shape.setCornerRadius(R); }
                self.shape.setBorderWidth(if key > 0.01 { 1.0 } else { 0.0 });
                if key > 0.01 { self.shape.setBorderColor(&NSColor::colorWithWhite_alpha(1.0, key)); }
            }
        }

        let k = if self.layout == Layout::Open { 1.0 - (-dt * 16.0).exp() } else { 1.0 - (-dt * 26.0).exp() };
        let to = (self.layout == Layout::Open) as i32 as f64;
        let tc = (self.layout == Layout::Compact) as i32 as f64;
        self.vis_open += (to - self.vis_open) * k;
        self.vis_compact += (tc - self.vis_compact) * k;
        if (self.vis_open - to).abs() < 0.003 { self.vis_open = to; }
        if (self.vis_compact - tc).abs() < 0.003 { self.vis_compact = tc; }

        self.hits.clear();
        self.layout_open(W, H, if self.layout == Layout::Open { p } else { 1.0 });
        self.layout_compact(W, H);
        if self.want_focus { self.apply_focus(); }

        // clicks (we poll the mouse so the island never blocks the menu bar)
        let mouse = unsafe { NSEvent::mouseLocation() };
        let buttons = unsafe { NSEvent::pressedMouseButtons() };
        let (down, right) = (buttons & 1 == 1, buttons & 2 == 2);
        let actual = self.frame_at(W, H);
        let inside = mouse.x >= actual.origin.x && mouse.x <= actual.origin.x + actual.size.width && mouse.y >= actual.origin.y - 1.0;
        if down && !self.mouse_was_down {
            if inside { self.on_click(mouse, actual); }
            else if self.open { self.close_panel(); }
        }
        self.mouse_was_down = down;
        self.right_was_down = right;
    }

    fn layout_open(&mut self, W: f64, H: f64, p: f64) {
        let s = self.s();
        let d = self.vis_open * smooth(0.55, 1.0, p);
        let pw = self.pw();
        let el = (W - pw) / 2.0;
        let m = 16.0 * s;
        let top = self.header_top();
        let hh = self.header_h();
        let icon = 22.0 * s;
        let btn = 20.0 * s;
        let gap = 10.0 * s;

        let gs = 17.0 * s;
        place(&self.gear, el + m, top + (hh - gs) / 2.0, gs, gs, H, d * 0.75);
        let ix = el + m + gs + 10.0 * s;
        place(&self.icon, ix, top + (hh - icon) / 2.0, icon, icon, H, d);
        let ring_x = el + pw - m - 18.0 * s;
        let send_x = ring_x - gap - 4.0 * s - btn;
        let mic_x = send_x - gap - btn;
        let cam_x = mic_x - gap - btn;
        let new_x = cam_x - gap - btn;
        let show_new = false;
        let fx = ix + icon + 10.0 * s;
        let fw = (if show_new { new_x } else { cam_x }) - 8.0 * s - fx;

        unsafe {
            let want = 15.0 * s;
            if self.field.font().map(|f| (f.pointSize() - want).abs() > 0.1).unwrap_or(true) {
                self.field.setFont(Some(&NSFont::systemFontOfSize_weight(want, NSFontWeightMedium)));
            }

        }
        place(&self.field, fx, top + (hh - 22.0 * s) / 2.0, fw.max(60.0), 22.0 * s, H, d);

        let attach = self.will_attach();
        let orange = srgb(ORANGE.0, ORANGE.1, ORANGE.2);
        let ready = !self.field_text().trim().is_empty() || attach;
        if self.vis_cache.0 != attach as i8 {
            self.vis_cache.0 = attach as i8;
            unsafe {
                let cam_c = if attach { orange.clone() } else { NSColor::colorWithWhite_alpha(0.42, 1.0) };
                self.cam.setContentTintColor(Some(&cam_c));
            }
            set_symbol(&self.cam, if attach { "camera.viewfinder" } else { "camera.metering.none" });
        }
        if self.vis_cache.1 != ready as i8 {
            self.vis_cache.1 = ready as i8;
            unsafe {
                let send_c = if ready { orange } else { NSColor::colorWithWhite_alpha(0.35, 1.0) };
                self.sendb.setContentTintColor(Some(&send_c));
            }
        }

        let by = top + (hh - btn) / 2.0;
        place(&self.newchat, new_x, by, btn, btn, H, if show_new { d * 0.85 } else { 0.0 });
        place(&self.cam, cam_x, by, btn, btn, H, d);
        place(&self.mic, mic_x, by, btn, btn, H, d);
        place(&self.sendb, send_x, by, btn, btn, H, d);

        // usage wheel
        let rs = 18.0 * s;
        self.ring.set_spin(-1.0);
        self.ring.set_pct(self.five);
        place(&self.ring, ring_x, top + (hh - rs) / 2.0, rs, rs, H, d);

        let five_txt = if self.five >= 0.0 { format!("{:.0}%", self.five * 100.0) } else { "—".into() };
        let week_txt = if self.week >= 0.0 { format!("{:.0}%", self.week * 100.0) } else { "—".into() };
        let reset = if self.five_reset > 0.0 {
            unsafe { format!(" · resets {}", self.time_fmt.stringFromDate(&NSDate::dateWithTimeIntervalSince1970(self.five_reset))) }
        } else { String::new() };
        let usage_line = format!("Usage: 5-hour {five_txt} · weekly {week_txt}{reset}");

        let below = top + hh;
        if self.has_convo() {
            self.question.set_size(12.0 * s);
            let q = format!("You: {}", self.q_text);
            self.question.set(&q);
            place(&self.question.v, el + m, below + 10.0 * s, pw - 2.0 * m, 16.0 * s, H, d * 0.9);
            let ay = below + 10.0 * s + 16.0 * s + 6.0 * s;
            let ah = self.answer_h();
            let st = self.status_text.clone();
            self.status.set_size(13.0 * s);
            self.status.set(&st);
            let show_status = self.shown_answer.is_empty() && !st.is_empty();
            place(&self.status.v, el + m, ay, pw - 2.0 * m, 18.0 * s, H, if show_status { d } else { 0.0 });
            place(&self.scroll, el + m - 2.0, ay, pw - 2.0 * m + 4.0, ah, H, if show_status { 0.0 } else { d });
            unsafe {
                let tw = pw - 2.0 * m;
                let f = self.text.frame();
                if (f.size.width - tw).abs() > 0.5 { self.text.setFrame(rect(0.0, 0.0, tw, f.size.height.max(ah))); }
            }
            self.usage.set_size(10.5 * s);
            self.usage.set(&usage_line);
            place(&self.usage.v, el + m, ay + ah + 8.0 * s, pw - 2.0 * m, 14.0 * s, H, d * 0.8);
            place(&self.hint.v, 0.0, 0.0, 1.0, 1.0, H, 0.0);
        } else {
            let hint = match &self.notice {
                Some((n, _)) => n.clone(),
                None => format!("{}  ·  ⏎ sends to Claude  ·  {}",
                    if attach { "Screen attached" } else { "Text only" }, usage_line.replace("Usage: ", "")),
            };
            self.hint.set_size(11.0 * s);
            self.hint.set(&hint);
            place(&self.hint.v, fx, below + 6.0 * s, pw - (fx - el) - m, 15.0 * s, H, d * 0.9);
            place(&self.question.v, 0.0, 0.0, 1.0, 1.0, H, 0.0);
            place(&self.status.v, 0.0, 0.0, 1.0, 1.0, H, 0.0);
            place(&self.scroll, 0.0, 0.0, 1.0, 1.0, H, 0.0);
            place(&self.usage.v, 0.0, 0.0, 1.0, 1.0, H, 0.0);
        }

        if d > 0.5 {
            let pad = 6.0 * s;
            let hb = |x: f64| rect(x - pad, top - pad, btn + 2.0 * pad, hh + 2.0 * pad);
            if show_new { self.hits.push((hb(new_x), Hit::NewChat)); }
            self.hits.push((hb(cam_x), Hit::Cam));
            self.hits.push((hb(mic_x), Hit::Mic));
            self.hits.push((hb(send_x), Hit::Send));
            self.hits.push((rect(fx, top - 4.0, fw, hh + 8.0), Hit::Field));
            self.hits.push((rect(el + m - pad, top - pad, gs + 2.0 * pad, hh + 2.0 * pad), Hit::Settings));
        }
    }

    fn layout_compact(&mut self, W: f64, H: f64) {
        let vis = self.vis_compact;
        let (nh, wing) = (self.nh, self.wing());
        let cw = self.nw + 2.0 * wing;
        let cl = (W - cw) / 2.0;
        let ic = nh - 12.0;
        let pulse = if self.job.is_some() { 0.7 + 0.3 * (self.start.elapsed().as_secs_f64() * 3.0).sin().abs() } else { 1.0 };
        place(&self.c_icon, cl + (wing - ic) / 2.0, 6.0, ic, ic, H, vis * pulse);
        let rs = nh * 0.5;
        let rx = cl + cw - wing / 2.0 - rs / 2.0;
        let warn = self.notice.is_some() as i8;
        if self.vis_cache.2 != warn {
            self.vis_cache.2 = warn;
            if warn == 1 {
                set_symbol(&self.c_done, "exclamationmark.circle.fill");
                unsafe { self.c_done.setContentTintColor(Some(&NSColor::systemOrangeColor())); }
            } else {
                set_symbol(&self.c_done, "checkmark.circle.fill");
                unsafe { self.c_done.setContentTintColor(Some(&NSColor::systemGreenColor())); }
            }
        }
        if self.job.is_some() || self.pending_shot.is_some() || self.shot_rx.is_some() {
            self.c_ring.set_spin((self.start.elapsed().as_secs_f64() * 300.0) % 360.0);
            place(&self.c_ring, rx, (nh - rs) / 2.0, rs, rs, H, vis);
            place(&self.c_done, rx, (nh - rs) / 2.0, rs, rs, H, 0.0);
        } else {
            place(&self.c_ring, rx, (nh - rs) / 2.0, rs, rs, H, 0.0);
            place(&self.c_done, rx, (nh - rs) / 2.0, rs, rs, H, vis);
        }
    }

    fn on_click(&mut self, mouse: NSPoint, frame: NSRect) {
        if !self.open { self.bump.v += 1.6; self.open_panel(); return; }
        self.pinned = true;
        let lx = mouse.x - frame.origin.x;
        let ly = (frame.origin.y + frame.size.height) - mouse.y;
        let hit = self.hits.iter().find(|(r, _)| in_rect(r, lx, ly)).map(|(_, h)| *h);
        match hit {
            Some(Hit::Cam) => { let cur = self.will_attach(); self.screen_override = Some(!cur); self.want_focus = true; }
            Some(Hit::Mic) => unsafe {
                let _ = self.panel.makeFirstResponder(Some(&self.field));
                NSApplication::sharedApplication(self.mtm).sendAction_to_from(sel!(startDictation:), None, None);
            },
            Some(Hit::Send) => self.submit(),
            Some(Hit::NewChat) => { self.new_chat(); self.want_focus = true; }
            Some(Hit::Settings) => { self.close_panel(); self.open_settings(); }
            Some(Hit::Field) | None => {}
        }
    }

    // ---------------- settings ----------------
    fn open_settings(&mut self) {
        if self.settings_win.is_none() {
            self.settings_win = Some(settings::SettingsWindow::new(self.mtm, &self.target, &self.settings));
        }
        if let Some(w) = &self.settings_win { w.show(self.mtm); self.dock_shown = true; }
    }

    fn handle_settings(&mut self, actions: Vec<isize>) {
        let Some(win) = &self.settings_win else { return };
        let old = self.settings.clone();
        let new = win.read(&self.settings);
        for tag in actions {
            match tag {
                settings::TAG_QUIT => { settings::cleanup_socket(); unsafe { NSApplication::sharedApplication(self.mtm).terminate(None); } }
                settings::TAG_UNINSTALL => {
                    if settings::confirm_uninstall(self.mtm) {
                        self.runner.cancel();
                        settings::uninstall();
                        unsafe { NSApplication::sharedApplication(self.mtm).terminate(None); }
                    }
                    return;
                }
                _ => {}
            }
        }
        if new.login != old.login { settings::set_login_item(new.login); }
        let changed = new.expanded_scale != old.expanded_scale || new.auto_send != old.auto_send || new.smart_screen != old.smart_screen
            || new.haptics != old.haptics || new.login != old.login;
        self.settings = new;
        if changed { self.settings.save(); }
        if let Some(w) = &self.settings_win { w.update_labels(&self.settings); }
    }
}

// ============================================================================
// main
// ============================================================================

fn main() {
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("-psn")).collect();
    // Only a plain launch (you opening the app) may show Settings. Anything else — old Claude Code
    // hooks, login item, stray arguments — must never pop the panel.
    let user_launch = args.is_empty();
    if args.iter().any(|a| a == "hook" || a == "notify") { return; } // leftovers from older versions
    let background = !user_launch;

    if UnixStream::connect(SOCK).is_ok() {
        if user_launch { send(&serde_json::json!({"kind": "settings"})); }
        return;
    }
    let _ = std::fs::remove_file(SOCK);
    let listener = match UnixListener::bind(SOCK) { Ok(l) => l, Err(e) => { eprintln!("socket: {e}"); return; } };

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let settings = Settings::load();
    let (stx, srx) = channel();
    spawn_socket(listener, stx);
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
    let white = NSColor::whiteColor();
    let grey = unsafe { NSColor::colorWithWhite_alpha(0.6, 1.0) };
    let orange = srgb(ORANGE.0, ORANGE.1, ORANGE.2);
    let green = unsafe { NSColor::systemGreenColor() };
    let (regular, medium) = unsafe { (NSFontWeightRegular, NSFontWeightMedium) };

    let shape = pill(mtm, &black, 9.0);
    unsafe { content.addSubview(&shape); }

    let claude_icon = unsafe { NSWorkspace::sharedWorkspace().iconForFile(&ns("/Applications/Claude.app")) };
    let icon = image_view(mtm);
    let c_icon = image_view(mtm);
    unsafe { icon.setImage(Some(&claude_icon)); c_icon.setImage(Some(&claude_icon)); }

    let field = unsafe {
        let f = NSTextField::textFieldWithString(&ns(""), mtm);
        f.setBezeled(false);
        f.setBordered(false);
        f.setDrawsBackground(false);
        f.setFocusRingType(NSFocusRingType::None);
        f.setTextColor(Some(&white));
        f.setFont(Some(&NSFont::systemFontOfSize_weight(15.0, medium)));
        f.setPlaceholderString(Some(&ns("Ask Claude…")));
        f
    };
    let cam = symbol_view(mtm, "camera.viewfinder", &orange);
    let mic = symbol_view(mtm, "mic.fill", &white);
    let sendb = symbol_view(mtm, "arrow.up.circle.fill", &orange);
    let newchat = symbol_view(mtm, "square.and.pencil", &grey);
    let gear = symbol_view(mtm, "gearshape.fill", &grey);
    let ring_v = ring::UsageRing::new(mtm);
    let c_ring = ring::UsageRing::new(mtm);
    let c_done = symbol_view(mtm, "checkmark.circle.fill", &green);
    let hint = Label::new(mtm, 11.0, regular, &grey);
    let question = Label::new(mtm, 12.0, medium, &grey);
    let status = Label::new(mtm, 13.0, medium, &orange);
    let usage = Label::new(mtm, 10.5, regular, &grey);

    let (scroll, text) = unsafe {
        let sv = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(0.0, 0.0, 400.0, 100.0));
        sv.setHasVerticalScroller(true);
        sv.setAutohidesScrollers(true);
        sv.setDrawsBackground(false);
        sv.setScrollerStyle(NSScrollerStyle::Overlay);
        sv.setBorderType(NSBorderType::NoBorder);
        let tv = NSTextView::initWithFrame(NSTextView::alloc(mtm), rect(0.0, 0.0, 400.0, 100.0));
        tv.setEditable(false);
        tv.setSelectable(true);
        tv.setDrawsBackground(false);
        tv.setRichText(false);
        tv.setVerticallyResizable(true);
        tv.setHorizontallyResizable(false);
        tv.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        tv.setTextContainerInset(NSSize::new(0.0, 0.0));
        if let Some(tc) = tv.textContainer() { tc.setWidthTracksTextView(true); tc.setLineFragmentPadding(2.0); }
        tv.setTextColor(Some(&white));
        tv.setFont(Some(&NSFont::systemFontOfSize(13.5)));
        sv.setDocumentView(Some(&tv));
        (sv, tv)
    };

    unsafe {
        let views: Vec<&NSView> = vec![&gear, &icon, &field, &cam, &mic, &sendb, &newchat, &ring_v, &hint.v, &question.v,
            &status.v, &usage.v, &scroll, &c_icon, &c_ring, &c_done];
        for v in views { v.setHidden(true); content.addSubview(v); }
        panel.orderFrontRegardless();
    }

    let time_fmt = unsafe { let f = NSDateFormatter::new(); f.setLocalizedDateFormatFromTemplate(&ns("jmm")); f };
    let key_flag = Rc::new(Cell::new(false));
    let key_code = Rc::new(Cell::new(0u8));
    let (five, week) = (settings.last_five, settings.last_week);

    let island = Rc::new(RefCell::new(Island {
        mtm, settings, haptics: haptics_init(), target: ActionTarget::new(mtm), settings_rx: srx,
        settings_win: None, dock_shown: false,
        panel, shape, screen: sf, nw, nh,
        w: Spring { x: nw, v: 0.0 }, h: Spring { x: nh, v: 0.0 }, r: Spring { x: 9.0, v: 0.0 }, bump: Spring { x: 0.0, v: 0.0 },
        layout: Layout::Idle, vis_open: 0.0, vis_compact: 0.0, hits: Vec::new(),
        mouse_was_down: false, right_was_down: false, last_tick: Instant::now(), start: Instant::now(), frame_n: 0, vis_cache: (-1, -1, -1), last_shape: (-1.0, -1.0, -1.0, -1.0),
        icon, field, cam, mic, sendb, newchat, gear, ring: ring_v, hint, question, status, usage, scroll, text,
        c_icon, c_ring, c_done,
        open: false, pinned: false, want_focus: false, hover_in: None, hover_out: None, key_flag: key_flag.clone(), key_code: key_code.clone(), prev_app: None, screen_override: None,
        runner: chat::Runner::default(), chat_tx, chat_rx, session: None, last_activity: Instant::now(),
        running: false, unseen: false, q_text: String::new(), answer: String::new(), shown_answer: String::new(),
        status_text: String::new(), pending_shot: None, shot_rx: None, job: None, sent_at: None, notice: None, last_ping: None, ping_at: Some(Instant::now() + Duration::from_secs(2)), five, week, five_reset: 0.0, time_fmt,
    }));

    // Return / Escape while the panel is open
    let (kf, kc) = (key_flag.clone(), key_code.clone());
    let key_block = RcBlock::new(move |e: NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { e.as_ref() };
        if kf.get() {
            let code = unsafe { ev.keyCode() };
            let shift = unsafe { ev.modifierFlags() }.contains(NSEventModifierFlags::Shift);
            if (code == 36 || code == 76) && !shift { kc.set(1); return std::ptr::null_mut(); }
            if code == 53 { kc.set(2); return std::ptr::null_mut(); }
        }
        e.as_ptr()
    });
    let _key_monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &key_block) };

    // 120 Hz render loop
    let isl = island.clone();
    let tick = RcBlock::new(move |_t: NonNull<NSTimer>| { if let Ok(mut i) = isl.try_borrow_mut() { i.tick(); } });
    let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(1.0 / 120.0, true, &tick) };
    unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes); }

    // A fresh start never opens Settings (macOS relaunches look like user launches).
    // Opening the app again while it's running is what shows Settings.
    let _ = background;
    app.run();
}
