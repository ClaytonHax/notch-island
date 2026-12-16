//! Frame pacing: the island's tick runs only when something needs it.
//!
//! ## API
//! ```ignore
//! let h = pacer::handle(mtm);              // before the island: backends take h.waker()
//! let w: pacer::Waker = h.waker();         // Clone + Send + Sync; w.wake() from any thread
//! // ... build the island ...
//! h.attach_view(&panel.contentView().unwrap()); // display link follows the panel's screen (optional but recommended)
//! pacer::start(&h, move || island.borrow_mut().tick()); // tick() -> Wants; runs once immediately
//! // every tick (or whenever the shape changes):
//! h.set_zone(rect_in_screen_coords);       // mouse inside (+6 pt) wakes the loop
//! h.set_zone_click_outside(open);          // while open, a click anywhere wakes (to close)
//! // from the local key monitor:
//! h.wake_now();                            // main thread; coalesced, never re-entrant
//! for ev in h.take_events() { ... }         // clicks/scrolls since last tick (no pressedMouseButtons polling)
//! ```
//!
//! ## What happens per `Wants`
//! - `Frame`: a `CADisplayLink` (from `NSView`/`NSScreen displayLinkWithTarget:selector:`, macOS 14+)
//!   calls tick on every vsync, so ProMotion gives 120 Hz while moving. Any pending timer is dropped.
//! - `After(d)`: the link is paused; one one-shot `NSTimer` fires after `d` with 10% tolerance so the
//!   OS can coalesce it. A later `After` replaces it (kept as is if the new deadline is within tolerance).
//!   `d <= 8 ms` is treated as `Frame`.
//! - `Idle`: link paused, no timer. The process is fully asleep until a wake source fires:
//!   mouse events in the zone (global + local `NSEvent` monitors, no permission needed), zone enter/leave,
//!   clicks outside while `set_zone_click_outside(true)`, `Waker::wake()`, `Handle::wake_now()`.
//!
//! Wakes are coalesced with one `AtomicBool` and delivered through `dispatch_async_f` on the main
//! queue, so a burst of N wakes costs one tick. A wake that arrives while the link is running is dropped
//! (the next frame ticks anyway). The tick closure is never called re-entrantly: a wake during a tick
//! just guarantees one more tick after it.
//!
//! Debug: `NI_PACER_DEBUG=1` prints ticks/s (frames, timers, wakes) every 5 s to stderr.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{define_class, msg_send, sel, AllocAnyThread, MainThreadMarker};
use objc2_app_kit::{NSEvent, NSEventMask, NSScreen, NSView};
use objc2_foundation::{NSObjectProtocol, NSRect, NSRunLoop, NSRunLoopCommonModes, NSTimer};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wants {
    /// Something is animating: call tick again on the next display frame.
    Frame,
    /// Nothing moving, but something time-based is pending (a timer, a progress bar): call again after this.
    After(Duration),
    /// Fully idle: only call again on a wake event.
    Idle,
}

/// A click/scroll the pacer saw in the zone (or anywhere, while `set_zone_click_outside(true)`).
/// Lets the island react to clicks without polling `pressedMouseButtons` every frame, and never
/// miss a quick click whose down and up land between two ticks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseEvent { pub kind: MouseKind, pub at: objc2_foundation::NSPoint, pub inside: bool }
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MouseKind { LeftDown, LeftUp, RightDown, Scroll { dx: f64, dy: f64 } }

impl Wants {
    /// The more urgent of two: Frame > shorter After > Idle. Fold every source of the tick with it.
    pub fn or(self, o: Wants) -> Wants {
        match (self, o) {
            (Wants::Frame, _) | (_, Wants::Frame) => Wants::Frame,
            (Wants::After(a), Wants::After(b)) => Wants::After(a.min(b)),
            (Wants::After(a), Wants::Idle) | (Wants::Idle, Wants::After(a)) => Wants::After(a),
            (Wants::Idle, Wants::Idle) => Wants::Idle,
        }
    }
    /// `Some(deadline)` -> After(time left) (Frame if already due); `None` -> Idle.
    pub fn until(deadline: Option<Instant>) -> Wants {
        match deadline {
            None => Wants::Idle,
            Some(t) => match t.checked_duration_since(Instant::now()) { Some(d) if !d.is_zero() => Wants::After(d), _ => Wants::Frame },
        }
    }
}

// ---------------------------------------------------------------- cross-thread wake

#[repr(C)]
struct DispatchQueue { _p: [u8; 0] }
extern "C" {
    static _dispatch_main_q: DispatchQueue;
    fn dispatch_async_f(q: *const DispatchQueue, ctx: *mut c_void, work: extern "C" fn(*mut c_void));
}

/// One wake in flight at a time: a burst of wakes becomes a single tick.
static WAKE_PENDING: AtomicBool = AtomicBool::new(false);

fn post_wake() {
    if !WAKE_PENDING.swap(true, Ordering::AcqRel) {
        unsafe { dispatch_async_f(&_dispatch_main_q, std::ptr::null_mut(), on_main_wake) };
    }
}

extern "C" fn on_main_wake(_: *mut c_void) {
    WAKE_PENDING.store(false, Ordering::Release);
    with_inner(|p| {
        p.stats_wake.set(p.stats_wake.get() + 1);
        // The next frame ticks anyway, unless the link has stalled (window off screen, display asleep).
        if p.link_on.get() && p.last_frame.get().elapsed() < Duration::from_millis(100) { return; }
        p.run_tick();
    });
}

/// Thread-safe: backends call `wake()` from any thread when they have news.
#[derive(Clone, Default)]
pub struct Waker;
impl Waker { pub fn wake(&self) { post_wake(); } }

// ---------------------------------------------------------------- main-thread state

thread_local! {
    static INNER: RefCell<Option<Rc<Inner>>> = const { RefCell::new(None) };
}
fn with_inner(f: impl FnOnce(&Rc<Inner>)) {
    let p = INNER.with(|i| i.borrow().clone());
    if let Some(p) = p { f(&p); }
}

struct Inner {
    tick: RefCell<Option<Box<dyn FnMut() -> Wants>>>,
    started: Cell<bool>,
    again: Cell<bool>,
    target: Retained<PacerTarget>,
    link: RefCell<Option<Retained<AnyObject>>>, // CADisplayLink
    link_on: Cell<bool>,
    last_frame: Cell<Instant>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    timer_due: Cell<Option<Instant>>,
    timer_block: RcBlock<dyn Fn(NonNull<NSTimer>)>,
    zone: Cell<NSRect>,
    inside: Cell<bool>,
    click_outside: Cell<bool>,
    events: RefCell<Vec<MouseEvent>>,
    _monitors: RefCell<Vec<Retained<AnyObject>>>,
    debug: bool,
    stats_at: Cell<Instant>,
    stats_frame: Cell<u32>,
    stats_timer: Cell<u32>,
    stats_wake: Cell<u32>,
    stats_tick: Cell<u32>,
    stats_mouse: Cell<u32>,
}

const ZONE_PAD: f64 = 6.0;

impl Inner {
    fn run_tick(&self) {
        // Taking the closure out doubles as the re-entrancy guard.
        let Some(mut f) = self.tick.borrow_mut().take() else {
            if self.started.get() { self.again.set(true); }
            return;
        };
        self.again.set(false);
        let mut w = f();
        *self.tick.borrow_mut() = Some(f);
        if self.again.replace(false) && w != Wants::Frame { w = Wants::Frame; } // woken mid-tick: one more
        self.stats_tick.set(self.stats_tick.get() + 1);
        self.apply(w);
        if self.debug { self.report(); }
    }

    fn apply(&self, w: Wants) {
        match w {
            Wants::Frame => { self.cancel_timer(); self.set_link(true); }
            Wants::After(d) if d <= Duration::from_millis(8) => { self.cancel_timer(); self.set_link(true); }
            Wants::After(d) => { self.set_link(false); self.arm_timer(d); }
            Wants::Idle => { self.set_link(false); self.cancel_timer(); }
        }
    }

    fn ensure_link(&self) {
        if self.link.borrow().is_some() { return; }
        let mtm = MainThreadMarker::new().expect("pacer on main thread");
        let screen = NSScreen::screens(mtm).firstObject().or_else(|| NSScreen::mainScreen(mtm));
        if let Some(s) = screen { self.install_link(unsafe { msg_send![&*s, displayLinkWithTarget: &*self.target, selector: sel!(step:)] }); }
    }

    fn install_link(&self, link: Retained<AnyObject>) {
        unsafe {
            let _: () = msg_send![&*link, setPaused: !self.link_on.get()];
            let range = FrameRateRange { minimum: 60.0, maximum: 120.0, preferred: 120.0 };
            let _: () = msg_send![&*link, setPreferredFrameRateRange: range];
            let _: () = msg_send![&*link, addToRunLoop: &*NSRunLoop::mainRunLoop(), forMode: NSRunLoopCommonModes];
        }
        if let Some(old) = self.link.replace(Some(link)) { unsafe { let _: () = msg_send![&*old, invalidate]; } }
    }

    fn set_link(&self, on: bool) {
        if on { self.ensure_link(); }
        if self.link_on.replace(on) == on { return; }
        if on { self.last_frame.set(Instant::now()); }
        if let Some(l) = self.link.borrow().as_ref() { unsafe { let _: () = msg_send![&**l, setPaused: !on]; } }
    }

    fn arm_timer(&self, d: Duration) {
        let due = Instant::now() + d;
        let tol = (d.as_secs_f64() * 0.1).clamp(0.002, 0.5);
        if let (Some(old), Some(_)) = (self.timer_due.get(), self.timer.borrow().as_ref()) {
            let diff = if old > due { old - due } else { due - old };
            if diff.as_secs_f64() <= tol { return; } // close enough: keep the armed one
        }
        self.cancel_timer();
        let t = unsafe { NSTimer::timerWithTimeInterval_repeats_block(d.as_secs_f64(), false, &self.timer_block) };
        t.setTolerance(tol);
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&t, NSRunLoopCommonModes) };
        *self.timer.borrow_mut() = Some(t);
        self.timer_due.set(Some(due));
    }

    fn cancel_timer(&self) {
        if let Some(t) = self.timer.borrow_mut().take() { t.invalidate(); }
        self.timer_due.set(None);
    }

    /// Mouse monitor body: a rect test, nothing else.
    fn on_mouse(&self, kind: Option<MouseKind>) {
        if self.debug { self.stats_mouse.set(self.stats_mouse.get() + 1); }
        let click = matches!(kind, Some(MouseKind::LeftDown | MouseKind::LeftUp | MouseKind::RightDown));
        let m = NSEvent::mouseLocation();
        let z = self.zone.get();
        let inside = m.x >= z.origin.x - ZONE_PAD && m.x <= z.origin.x + z.size.width + ZONE_PAD
            && m.y >= z.origin.y - ZONE_PAD && m.y <= z.origin.y + z.size.height + ZONE_PAD;
        let changed = self.inside.replace(inside) != inside;
        if let Some(k) = kind {
            if inside || (click && self.click_outside.get()) {
                let mut q = self.events.borrow_mut();
                if q.len() < 32 { q.push(MouseEvent { kind: k, at: m, inside }); }
            }
        }
        if inside || changed || (click && self.click_outside.get()) {
            if !self.link_on.get() { post_wake(); }
        }
    }

    fn report(&self) {
        let el = self.stats_at.get().elapsed();
        if el < Duration::from_secs(5) { return; }
        let s = el.as_secs_f64();
        eprintln!("[pacer] {:.1} ticks/s (frames {:.1}/s, timers {:.1}/s, wakes {:.1}/s, mouse events {:.1}/s) link={} timer={:?}",
            self.stats_tick.get() as f64 / s, self.stats_frame.get() as f64 / s, self.stats_timer.get() as f64 / s,
            self.stats_wake.get() as f64 / s, self.stats_mouse.get() as f64 / s, self.link_on.get(), self.timer_due.get().map(|d| d.saturating_duration_since(Instant::now())));
        self.stats_at.set(Instant::now());
        for c in [&self.stats_tick, &self.stats_frame, &self.stats_timer, &self.stats_wake, &self.stats_mouse] { c.set(0); }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FrameRateRange { minimum: f32, maximum: f32, preferred: f32 }
unsafe impl objc2::Encode for FrameRateRange {
    const ENCODING: objc2::Encoding = objc2::Encoding::Struct("CAFrameRateRange", &[f32::ENCODING, f32::ENCODING, f32::ENCODING]);
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "NIPacerTarget"]
    struct PacerTarget;

    unsafe impl NSObjectProtocol for PacerTarget {}

    impl PacerTarget {
        #[unsafe(method(step:))]
        fn step(&self, _link: &AnyObject) {
            with_inner(|p| {
                if !p.link_on.get() { return; }
                p.last_frame.set(Instant::now());
                p.stats_frame.set(p.stats_frame.get() + 1);
                p.run_tick();
            });
        }
    }
);

impl PacerTarget {
    fn new() -> Retained<Self> { unsafe { msg_send![Self::alloc(), init] } }
}

// ---------------------------------------------------------------- public handle

/// Main-thread handle the island keeps to tell the pacer where the mouse matters.
#[derive(Clone)]
pub struct Handle { inner: Rc<Inner> }

impl Handle {
    /// Screen-coordinate rect; mouse moves/clicks inside it (plus 6 pt) wake the loop, and so does
    /// the cursor entering or leaving it. Cheap: call it every tick.
    pub fn set_zone(&self, r: NSRect) { self.inner.zone.set(r); }
    /// While true, a click anywhere on screen wakes the loop (the open island closes on outside clicks).
    pub fn set_zone_click_outside(&self, on: bool) { self.inner.click_outside.set(on); }
    pub fn waker(&self) -> Waker { Waker }
    /// Main thread: ask for a tick soon (coalesced, never re-entrant). Use from key monitors etc.
    pub fn wake_now(&self) {
        if self.inner.tick.borrow().is_none() { self.inner.again.set(true); }
        if !self.inner.link_on.get() { post_wake(); }
    }
    /// Drive frames from this view's display link, so it follows the window to whatever screen it is on.
    /// Call after the view is in its window. Without it the first `NSScreen` (built-in display) is used.
    pub fn attach_view(&self, v: &NSView) {
        let link: Retained<AnyObject> = unsafe { msg_send![v, displayLinkWithTarget: &*self.inner.target, selector: sel!(step:)] };
        self.inner.install_link(link);
    }
    /// Clicks/scrolls seen since the last call (oldest first). Call once per tick; cheap when empty.
    pub fn take_events(&self) -> Vec<MouseEvent> {
        let mut q = self.inner.events.borrow_mut();
        if q.is_empty() { Vec::new() } else { std::mem::take(&mut *q) }
    }
    /// True while frames are being driven at display rate (for diagnostics).
    pub fn animating(&self) -> bool { self.inner.link_on.get() }
}

/// Attach the tick and run it once now. `tick` is called on the main thread, never re-entrantly.
pub fn start(h: &Handle, tick: impl FnMut() -> Wants + 'static) {
    *h.inner.tick.borrow_mut() = Some(Box::new(tick));
    h.inner.started.set(true);
    h.inner.stats_at.set(Instant::now());
    h.inner.run_tick();
}

/// Created before the island so backends can get a waker; `start` attaches the tick later.
/// Calling it again returns the same pacer.
pub fn handle(mtm: MainThreadMarker) -> Handle {
    if let Some(p) = INNER.with(|i| i.borrow().clone()) { return Handle { inner: p }; }
    let _ = mtm;
    let timer_block = RcBlock::new(|_t: NonNull<NSTimer>| {
        with_inner(|p| {
            *p.timer.borrow_mut() = None;
            p.timer_due.set(None);
            p.stats_timer.set(p.stats_timer.get() + 1);
            p.run_tick();
        })
    });
    let inner = Rc::new(Inner {
        tick: RefCell::new(None), started: Cell::new(false), again: Cell::new(false),
        target: PacerTarget::new(), link: RefCell::new(None), link_on: Cell::new(false), last_frame: Cell::new(Instant::now()),
        timer: RefCell::new(None), timer_due: Cell::new(None), timer_block,
        zone: Cell::new(NSRect::ZERO), inside: Cell::new(false), click_outside: Cell::new(false), events: RefCell::new(Vec::new()),
        _monitors: RefCell::new(Vec::new()),
        debug: std::env::var_os("NI_PACER_DEBUG").is_some(),
        stats_at: Cell::new(Instant::now()), stats_frame: Cell::new(0), stats_timer: Cell::new(0),
        stats_wake: Cell::new(0), stats_tick: Cell::new(0), stats_mouse: Cell::new(0),
    });
    INNER.with(|i| *i.borrow_mut() = Some(inner.clone()));

    let mask = NSEventMask::MouseMoved | NSEventMask::LeftMouseDown | NSEventMask::LeftMouseUp
        | NSEventMask::RightMouseDown | NSEventMask::LeftMouseDragged | NSEventMask::ScrollWheel;
    let kind_of = |e: &NSEvent| -> Option<MouseKind> {
        match e.r#type().0 {
            1 => Some(MouseKind::LeftDown),
            2 => Some(MouseKind::LeftUp),
            3 => Some(MouseKind::RightDown),
            22 => Some(MouseKind::Scroll { dx: e.scrollingDeltaX(), dy: e.scrollingDeltaY() }),
            _ => None, // moves and drags: zone test only
        }
    };
    let global = RcBlock::new(move |e: NonNull<NSEvent>| {
        let c = kind_of(unsafe { e.as_ref() });
        with_inner(|p| p.on_mouse(c));
    });
    let local = RcBlock::new(move |e: NonNull<NSEvent>| -> *mut NSEvent {
        let c = kind_of(unsafe { e.as_ref() });
        with_inner(|p| p.on_mouse(c));
        e.as_ptr()
    });
    let mut mons = inner._monitors.borrow_mut();
    if let Some(m) = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &global) { mons.push(m); }
    if let Some(m) = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &local) } { mons.push(m); }
    drop(mons);
    Handle { inner }
}
