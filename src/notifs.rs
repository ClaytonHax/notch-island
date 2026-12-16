//! Mirrors macOS notifications into the island.
//!
//! macOS keeps delivered notifications in a SQLite database
//! (`~/Library/Group Containers/group.com.apple.usernoted/db2/db`, WAL mode) that needs Full Disk
//! Access. A background thread blocks in `kevent` on the db and db-wal files (push, no sleeping),
//! debounces ~150 ms, then reads rows newer than the last seen `rec_id` through a short-lived
//! read-only connection. Disabled = no thread, no file handles.

use std::collections::HashMap;
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::*;

use crate::pacer::Waker;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Notif {
    pub id: i64,
    pub bundle: String,
    pub app_name: String,
    pub title: String,
    pub subtitle: String,
    pub body: String,
    /// unix seconds
    pub date: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access { Ok, NeedsFullDiskAccess, Unavailable, Off }

const OWN_BUNDLE: &str = "com.clayton.dynamicisland";
/// Seconds between the Unix epoch and the Core Data reference date (2001-01-01).
const CORE_DATA_EPOCH: f64 = 978_307_200.0;
const KEEP: usize = 20;

enum Msg {
    /// Initial snapshot (most recent first) and access state.
    Initial(Vec<Notif>, Access),
    /// Newly arrived (oldest first).
    New(Vec<Notif>),
    Access(Access),
}

pub struct Notifs {
    waker: Waker,
    enabled: bool,
    access: Access,
    recent: Vec<Notif>,
    rx: Option<Receiver<Msg>>,
    /// Dropping this closes the pipe, which wakes the worker's kqueue and makes it exit.
    _stop: Option<OwnedFd>,
    /// Messages already drained from `rx` but not yet returned by `poll()`.
    pending: Vec<Notif>,
}

impl Notifs {
    pub fn new(waker: Waker) -> Notifs {
        Notifs { waker, enabled: false, access: Access::Off, recent: Vec::new(), rx: None, _stop: None, pending: Vec::new() }
    }

    pub fn set_enabled(&mut self, on: bool) {
        if on == self.enabled { return; }
        self.enabled = on;
        if on {
            let mut fds = [0i32; 2];
            if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 { self.access = Access::Unavailable; return; }
            let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
            let (tx, rx) = channel::<Msg>();
            let waker = self.waker.clone();
            if std::thread::Builder::new().name("notifs".into()).spawn(move || worker(r, tx, waker)).is_err() {
                self.access = Access::Unavailable;
                return;
            }
            self.access = Access::Ok; // optimistic until the worker reports otherwise
            self._stop = Some(w);
            self.rx = Some(rx);
        } else {
            self._stop = None; // closes the pipe, worker exits
            self.rx = None;
            self.access = Access::Off;
            self.recent.clear();
            self.pending.clear();
        }
    }

    /// Newly arrived since the last poll (oldest first).
    pub fn poll(&mut self) -> Vec<Notif> {
        let Some(rx) = &self.rx else { return Vec::new() };
        let mut fresh = Vec::new();
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Initial(list, acc) => { self.recent = list; self.access = acc; }
                Msg::Access(acc) => self.access = acc,
                Msg::New(list) => {
                    for n in list {
                        self.recent.insert(0, n.clone());
                        fresh.push(n);
                    }
                    self.recent.truncate(KEEP);
                }
            }
        }
        fresh
    }

    /// Most recent first, at most ~20.
    pub fn recent(&self) -> &[Notif] { &self.recent }
    pub fn access(&self) -> Access { self.access }
    pub fn dismiss(&mut self, id: i64) { self.recent.retain(|n| n.id != id); }
    pub fn clear(&mut self) { self.recent.clear(); }

    /// Opens System Settings → Privacy & Security → Full Disk Access.
    pub fn open_access_settings() {
        spawn_open(vec!["x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles".to_string()]);
    }

    /// Activate the app that posted it.
    pub fn open(n: &Notif) {
        if n.bundle.is_empty() { return; }
        spawn_open(vec!["-b".to_string(), n.bundle.clone()]);
    }
}

fn spawn_open(args: Vec<String>) {
    std::thread::spawn(move || { let _ = std::process::Command::new("/usr/bin/open").args(&args).status(); });
}

// ------------------------------------------------------------------------------------------------
// Worker
// ------------------------------------------------------------------------------------------------

fn db_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Group Containers/group.com.apple.usernoted/db2/db"))
}

/// Cheap file-system level probe; distinguishes "no Full Disk Access" from "doesn't exist".
fn probe(path: &PathBuf) -> Access {
    match std::fs::File::open(path) {
        Ok(_) => Access::Ok,
        Err(e) => match e.kind() {
            std::io::ErrorKind::PermissionDenied => Access::NeedsFullDiskAccess,
            _ => Access::Unavailable,
        },
    }
}

struct Reader {
    names: HashMap<String, String>,
    last_id: i64,
    /// Kept open between write bursts (usernoted writes often); dropped on error or db replacement.
    conn: Option<rusqlite::Connection>,
}

fn worker(stop_r: OwnedFd, out: Sender<Msg>, waker: Waker) {
    let Some(path) = db_path() else { let _ = out.send(Msg::Initial(Vec::new(), Access::Unavailable)); waker.wake(); return };
    let kq = unsafe { libc::kqueue() };
    if kq < 0 { let _ = out.send(Msg::Initial(Vec::new(), Access::Unavailable)); waker.wake(); return }
    let kq = unsafe { OwnedFd::from_raw_fd(kq) };
    let kqfd = kq.as_raw_fd();
    // Stop pipe: becomes readable (EOF) when the owner drops the write end.
    kevent_add(kqfd, stop_r.as_raw_fd() as usize, libc::EVFILT_READ, libc::EV_ADD, 0);

    let mut rd = Reader { names: HashMap::new(), last_id: 0, conn: None };
    let mut access = probe(&path);
    let mut sent_initial = false;
    let mut reported = Access::Off;
    let mut watches: Vec<OwnedFd> = Vec::new();

    loop {
        // (Re)establish the access state and the file watches.
        if access != Access::Ok { access = probe(&path); }
        if access == Access::Ok && !sent_initial {
            match initial_load(&path, &mut rd) {
                Some(list) => { let _ = out.send(Msg::Initial(list, Access::Ok)); sent_initial = true; }
                None => { access = Access::Unavailable; }
            }
            waker.wake();
        } else if access != Access::Ok && access != reported {
            reported = access;
            let _ = out.send(Msg::Access(access));
            waker.wake();
        }
        if access == Access::Ok && watches.is_empty() {
            let wal = PathBuf::from(format!("{}-wal", path.display()));
            for p in [&path, &wal] {
                if let Some(fd) = open_evt(p) {
                    kevent_add(kqfd, fd.as_raw_fd() as usize, libc::EVFILT_VNODE, libc::EV_ADD | libc::EV_CLEAR,
                        libc::NOTE_WRITE | libc::NOTE_EXTEND | libc::NOTE_DELETE | libc::NOTE_RENAME | libc::NOTE_ATTRIB);
                    watches.push(fd);
                }
            }
        }

        // Block. While access is missing, retry once a minute (the user may have just granted it).
        let timeout = if access == Access::Ok { None } else { Some(Duration::from_secs(60)) };
        let (n, stop, reopen) = wait(kqfd, stop_r.as_raw_fd(), timeout);
        if stop { return; }
        if n == 0 { access = Access::Off; continue; } // timed out while waiting for access: re-probe
        if reopen { watches.clear(); rd.conn = None; }

        // Debounce: absorb the burst of writes.
        let mut reopen2 = false;
        for _ in 0..8 {
            let (m, stop, r) = wait(kqfd, stop_r.as_raw_fd(), Some(Duration::from_millis(150)));
            if stop { return; }
            reopen2 |= r;
            if m == 0 { break; }
        }
        if reopen2 { watches.clear(); rd.conn = None; }

        let list = autoreleasepool(|_| fetch_new(&path, &mut rd));
        match list {
            Some(v) if !v.is_empty() => { let _ = out.send(Msg::New(v)); waker.wake(); }
            Some(_) => {}
            None => { access = probe(&path); let _ = out.send(Msg::Access(access)); waker.wake(); }
        }
    }
}

fn open_evt(p: &PathBuf) -> Option<OwnedFd> {
    let c = CString::new(p.to_str()?).ok()?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_EVTONLY) };
    if fd < 0 { None } else { Some(unsafe { OwnedFd::from_raw_fd(fd) }) }
}

fn kevent_add(kq: i32, ident: usize, filter: i16, flags: u16, fflags: u32) {
    let ev = libc::kevent { ident, filter, flags, fflags, data: 0, udata: std::ptr::null_mut() };
    unsafe { libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
}

/// Blocks in kevent. Returns (events received, stop requested, a watched file was deleted/renamed).
fn wait(kq: i32, stop_fd: i32, timeout: Option<Duration>) -> (usize, bool, bool) {
    let mut evs: [libc::kevent; 4] = unsafe { std::mem::zeroed() };
    let ts = timeout.map(|d| libc::timespec { tv_sec: d.as_secs() as libc::time_t, tv_nsec: d.subsec_nanos() as _ });
    let tsp = ts.as_ref().map(|t| t as *const libc::timespec).unwrap_or(std::ptr::null());
    let n = unsafe { libc::kevent(kq, std::ptr::null(), 0, evs.as_mut_ptr(), 4, tsp) };
    if n < 0 {
        // EINTR or similar: treat as a spurious wake with nothing to do.
        return (0, false, false);
    }
    let mut stop = false;
    let mut reopen = false;
    for ev in evs.iter().take(n as usize) {
        if ev.filter == libc::EVFILT_READ && ev.ident == stop_fd as usize { stop = true; }
        if ev.filter == libc::EVFILT_VNODE && ev.fflags & (libc::NOTE_DELETE | libc::NOTE_RENAME) != 0 { reopen = true; }
    }
    (n as usize, stop, reopen)
}

fn open_db(path: &PathBuf) -> Option<rusqlite::Connection> {
    use rusqlite::OpenFlags;
    let c = rusqlite::Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
    let _ = c.busy_timeout(Duration::from_millis(500));
    Some(c)
}

fn initial_load(path: &PathBuf, rd: &mut Reader) -> Option<Vec<Notif>> {
    autoreleasepool(|_| {
        let db = open_db(path)?;
        rd.last_id = db.query_row("SELECT COALESCE(MAX(rec_id), 0) FROM record", [], |r| r.get::<_, i64>(0)).ok()?;
        let mut st = db.prepare(
            "SELECT r.rec_id, a.identifier, r.delivered_date, r.data FROM record r \
             LEFT JOIN app a ON a.app_id = r.app_id ORDER BY r.rec_id DESC LIMIT 60").ok()?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<f64>>(2)?, r.get::<_, Option<Vec<u8>>>(3)?))).ok()?;
        let mut out = Vec::new();
        for row in rows.flatten() {
            if out.len() >= KEEP { break; }
            if let Some(n) = build(row, rd) { out.push(n); }
        }
        Some(out)
    })
}

fn fetch_new(path: &PathBuf, rd: &mut Reader) -> Option<Vec<Notif>> {
    // Reuse the connection; on any failure, retry once with a fresh one.
    if rd.conn.is_some() {
        if let Some(v) = fetch_with(rd) { return Some(v); }
        rd.conn = None;
    }
    rd.conn = Some(open_db(path)?);
    let r = fetch_with(rd);
    if r.is_none() { rd.conn = None; }
    r
}

fn fetch_with(rd: &mut Reader) -> Option<Vec<Notif>> {
    let conn = rd.conn.take()?;
    let r = fetch_rows(&conn, rd);
    rd.conn = Some(conn);
    r
}

fn fetch_rows(db: &rusqlite::Connection, rd: &mut Reader) -> Option<Vec<Notif>> {
    let max: i64 = db.query_row("SELECT COALESCE(MAX(rec_id), 0) FROM record", [], |r| r.get(0)).ok()?;
    // rec_id is not AUTOINCREMENT: if the newest rows were deleted, ids can be reused.
    if max < rd.last_id { rd.last_id = max; }
    if max == rd.last_id { return Some(Vec::new()); }
    let mut st = db.prepare(
        "SELECT r.rec_id, a.identifier, r.delivered_date, r.data FROM record r \
         LEFT JOIN app a ON a.app_id = r.app_id WHERE r.rec_id > ?1 ORDER BY r.rec_id ASC LIMIT 50").ok()?;
    let rows = st.query_map([rd.last_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<f64>>(2)?, r.get::<_, Option<Vec<u8>>>(3)?))).ok()?;
    let mut out = Vec::new();
    let mut newest = rd.last_id;
    for row in rows.flatten() {
        newest = newest.max(row.0);
        if let Some(n) = build(row, rd) { out.push(n); }
    }
    rd.last_id = newest;
    Some(out)
}

type Row = (i64, Option<String>, Option<f64>, Option<Vec<u8>>);

fn build((id, ident, date, data): Row, rd: &mut Reader) -> Option<Notif> {
    let data = data?;
    let (mut bundle, title, subtitle, body) = parse_plist(&data)?;
    if let Some(i) = ident { if !i.is_empty() { bundle = i; } }
    if bundle == OWN_BUNDLE { return None; }
    if title.is_empty() && subtitle.is_empty() && body.is_empty() { return None; }
    let app_name = rd.names.entry(bundle.clone()).or_insert_with(|| resolve_name(&bundle)).clone();
    Some(Notif { id, bundle, app_name, title, subtitle, body, date: date.unwrap_or(0.0) + CORE_DATA_EPOCH })
}

/// (bundle, title, subtitle, body) from the binary plist stored in `record.data`.
fn parse_plist(data: &[u8]) -> Option<(String, String, String, String)> {
    let nsdata = NSData::with_bytes(data);
    let mut fmt: NSPropertyListFormat = NSPropertyListFormat::BinaryFormat_v1_0;
    let obj = unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(&nsdata, NSPropertyListReadOptions::empty(), &mut fmt)
    }.ok()?;
    let root = obj.downcast_ref::<NSDictionary>()?;
    let s = |d: &NSDictionary, k: &str| -> String {
        let key = NSString::from_str(k);
        d.objectForKey(&key).and_then(|o| o.downcast_ref::<NSString>().map(|x| x.to_string())).unwrap_or_default()
    };
    let bundle = s(root, "app");
    let key = NSString::from_str("req");
    let req = root.objectForKey(&key)?;
    let req = req.downcast_ref::<NSDictionary>()?;
    Some((bundle, s(req, "titl"), s(req, "subt"), s(req, "body")))
}

/// Display name for a bundle id, e.g. "com.apple.MobileSMS" -> "Messages".
fn resolve_name(bundle: &str) -> String {
    let fallback = || bundle.rsplit('.').next().unwrap_or(bundle).to_string();
    let id = NSString::from_str(bundle);
    let ws = NSWorkspace::sharedWorkspace();
    let Some(url) = (unsafe { ws.URLForApplicationWithBundleIdentifier(&id) }) else { return fallback() };
    let Some(path) = url.path() else { return fallback() };
    let name = NSFileManager::defaultManager().displayNameAtPath(&path).to_string();
    let name = name.strip_suffix(".app").unwrap_or(&name).to_string();
    if name.is_empty() { fallback() } else { name }
}
