//! Upcoming events via EventKit.
//!
//! Disabled = nothing runs. Enabled = one worker thread that blocks on a channel. It wakes only for
//! (a) EKEventStoreChangedNotification, (b) the next event start/end/midnight boundary (one-shot
//! `recv_timeout`, capped at 1 h as a guard against clock skew across sleep), (c) an explicit request.
//! Access is never requested unless `request_access()` is called.

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject};
use objc2_app_kit::NSColorSpace;
use objc2_event_kit::*;
use objc2_foundation::*;

use crate::pacer::Waker;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Event {
    pub title: String,
    /// unix seconds
    pub start: f64,
    pub end: f64,
    pub all_day: bool,
    pub calendar_color: (f64, f64, f64),
    pub location: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access { Ok, Denied, NotAsked, Off }

enum Msg { Refresh, RequestAccess, Quit }

struct Update { access: Access, events: Vec<Event> }

pub struct Calendar {
    waker: Waker,
    enabled: bool,
    access: Access,
    events: Vec<Event>,
    tx: Option<Sender<Msg>>,
    rx: Option<Receiver<Update>>,
    observer: Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

fn now_unix() -> f64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0) }

fn current_access() -> Access {
    let st = unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) };
    if st == EKAuthorizationStatus::FullAccess { Access::Ok }
    else if st == EKAuthorizationStatus::NotDetermined { Access::NotAsked }
    else { Access::Denied }
}

impl Calendar {
    /// Main thread. Starts nothing until `set_enabled(true)`.
    pub fn new(waker: Waker) -> Calendar {
        Calendar { waker, enabled: false, access: Access::Off, events: Vec::new(), tx: None, rx: None, observer: None }
    }

    pub fn set_enabled(&mut self, on: bool) {
        if on == self.enabled { return; }
        self.enabled = on;
        if on {
            self.access = current_access();
            let (tx, wrx) = channel::<Msg>();
            let (rtx, rx) = channel::<Update>();
            // Store-changed notifications: delivered on the main queue, forwarded to the worker.
            let ctx = tx.clone();
            let block = RcBlock::new(move |_n: std::ptr::NonNull<NSNotification>| { let _ = ctx.send(Msg::Refresh); });
            let center = NSNotificationCenter::defaultCenter();
            let name: &NSString = unsafe { EKEventStoreChangedNotification };
            let obs = unsafe {
                center.addObserverForName_object_queue_usingBlock(Some(name), None, Some(&NSOperationQueue::mainQueue()), &block)
            };
            self.observer = Some(obs);
            let waker = self.waker.clone();
            let wtx = tx.clone();
            let _ = std::thread::Builder::new().name("calendar".into()).spawn(move || worker(wrx, wtx, rtx, waker));
            let _ = tx.send(Msg::Refresh);
            self.tx = Some(tx);
            self.rx = Some(rx);
        } else {
            if let Some(o) = self.observer.take() { unsafe { NSNotificationCenter::defaultCenter().removeObserver(o.as_ref()) }; }
            if let Some(tx) = self.tx.take() { let _ = tx.send(Msg::Quit); }
            self.rx = None;
            self.access = Access::Off;
            self.events.clear();
        }
    }

    /// true if `upcoming()` or `access()` changed.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        let mut changed = false;
        while let Ok(u) = rx.try_recv() {
            if u.access != self.access { self.access = u.access; changed = true; }
            if u.events != self.events { self.events = u.events; changed = true; }
        }
        changed
    }

    /// The rest of today plus tomorrow, soonest first, at most ~6.
    pub fn upcoming(&self) -> &[Event] { &self.events }
    pub fn access(&self) -> Access { self.access }

    /// Shows the system permission prompt (only if not yet asked). Call when the user opens the calendar tab.
    pub fn request_access(&mut self) {
        if let Some(tx) = &self.tx { let _ = tx.send(Msg::RequestAccess); }
    }

    pub fn open_app() {
        std::thread::spawn(|| { let _ = std::process::Command::new("/usr/bin/open").args(["-b", "com.apple.iCal"]).status(); });
    }
}

fn worker(rx: Receiver<Msg>, tx: Sender<Msg>, out: Sender<Update>, waker: Waker) {
    let mut store: Retained<EKEventStore> = unsafe { EKEventStore::new() };
    let mut last_access = Access::Off;
    let mut next_wake = Duration::from_secs(3600);
    loop {
        match rx.recv_timeout(next_wake) {
            Ok(Msg::Quit) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(Msg::RequestAccess) => {
                if current_access() == Access::NotAsked {
                    let t = tx.clone();
                    let done = RcBlock::new(move |_g: Bool, _e: *mut NSError| { let _ = t.send(Msg::Refresh); });
                    unsafe { store.requestFullAccessToEventsWithCompletion(RcBlock::as_ptr(&done)) };
                }
                continue;
            }
            Ok(Msg::Refresh) => {
                // A sync posts EKEventStoreChangedNotification in bursts: absorb them, fetch once.
                let mut ask = false;
                loop {
                    match rx.recv_timeout(Duration::from_millis(300)) {
                        Ok(Msg::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                        Ok(Msg::RequestAccess) => ask = true,
                        Ok(Msg::Refresh) => {}
                        Err(RecvTimeoutError::Timeout) => break,
                    }
                }
                if ask { let _ = tx.send(Msg::RequestAccess); }
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        let access = current_access();
        if access == Access::Ok && last_access != Access::Ok { store = unsafe { EKEventStore::new() }; }
        last_access = access;
        // Long-lived thread: EventKit autoreleases heavily; drain per refresh or memory grows forever.
        let (events, nw) = objc2::rc::autoreleasepool(|_| {
            let events = if access == Access::Ok { fetch(&store) } else { Vec::new() };
            let nw = next_boundary(&events);
            (events, nw)
        });
        next_wake = nw;
        if out.send(Update { access, events }).is_err() { return; }
        waker.wake();
    }
}

fn fetch(store: &EKEventStore) -> Vec<Event> {
    let now = now_unix();
    let cal = NSCalendar::currentCalendar();
    // Start of the day after tomorrow = end of tomorrow.
    let end = cal.startOfDayForDate(&NSDate::dateWithTimeIntervalSinceNow(2.0 * 86400.0));
    let start = NSDate::dateWithTimeIntervalSinceNow(0.0);
    let mut out: Vec<Event> = Vec::new();
    unsafe {
        let pred = store.predicateForEventsWithStartDate_endDate_calendars(&start, &end, None);
        let events = store.eventsMatchingPredicate(&pred);
        for e in events.iter() {
            let s = e.startDate().timeIntervalSince1970();
            let en = e.endDate().timeIntervalSince1970();
            if en <= now { continue; }
            let color = e.calendar().and_then(|c| {
                let col = c.color();
                let rgb = col.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
                Some((rgb.redComponent(), rgb.greenComponent(), rgb.blueComponent()))
            }).unwrap_or((0.4, 0.6, 1.0));
            out.push(Event {
                title: e.title().to_string(),
                start: s, end: en, all_day: e.isAllDay(),
                calendar_color: color,
                location: e.location().map(|l| l.to_string()).unwrap_or_default(),
            });
        }
    }
    out.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    out.truncate(6);
    out
}

/// Time until the next moment the list could change by itself: an event starting/ending, or midnight.
fn next_boundary(events: &[Event]) -> Duration {
    let now = now_unix();
    let mut best = 3600.0_f64;
    for e in events {
        for t in [e.start, e.end] { if t > now && t - now < best { best = t - now; } }
    }
    let cal = NSCalendar::currentCalendar();
    let midnight = cal.startOfDayForDate(&NSDate::dateWithTimeIntervalSinceNow(86400.0)).timeIntervalSince1970();
    if midnight > now && midnight - now < best { best = midnight - now; }
    Duration::from_secs_f64(best.max(1.0) + 0.5)
}
