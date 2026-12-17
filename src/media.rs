//! Now Playing for Apple Music and Spotify.
//!
//! Push only: both players broadcast state changes as distributed notifications, which carry the
//! track info in `userInfo`. A single worker thread sleeps on a channel; it runs `osascript` only
//! (a) once at startup for players that are already running, (b) to read Music's playback position
//! when a notification arrives (Music omits it), (c) to fetch artwork when the track changes, and
//! (d) for transport commands. A player that is not running is never touched (AppleScript would
//! launch it).

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_app_kit::{NSRunningApplication, NSWorkspace, NSWorkspaceApplicationKey, NSWorkspaceDidTerminateApplicationNotification};
use objc2_foundation::*;

use crate::pacer::Waker;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Source { #[default] None, Music, Spotify }

#[derive(Clone, PartialEq, Debug, Default)]
pub struct NowPlaying {
    pub source: Source,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// seconds; 0 = unknown
    pub duration: f64,
    /// seconds into the track at `position_at` (unix seconds). While playing, the UI extrapolates.
    pub position: f64,
    pub position_at: f64,
    /// PNG/JPEG on disk; bump of `art_version` means reload it.
    pub art_path: Option<String>,
    pub art_version: u64,
    /// Shuffle on, repeat 0 off / 1 all / 2 one. Valid once `modes_known` (read on track change and on toggle).
    pub shuffle: bool,
    pub repeat: u8,
    pub modes_known: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Cmd { PlayPause, Next, Previous, Seek(f64), Shuffle, Repeat }

const MUSIC_ID: &str = "com.apple.Music";
const SPOTIFY_ID: &str = "com.spotify.client";

fn bundle_of(s: Source) -> Option<&'static str> {
    match s { Source::Music => Some(MUSIC_ID), Source::Spotify => Some(SPOTIFY_ID), Source::None => None }
}

fn now_unix() -> f64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0) }

// ------------------------------------------------------------------------------------------------
// Public handle (main thread)
// ------------------------------------------------------------------------------------------------

type Token = Retained<ProtocolObject<dyn NSObjectProtocol>>;

pub struct Media {
    waker: Waker,
    enabled: bool,
    state: NowPlaying,
    dirty: bool,
    tx: Option<Sender<Work>>,
    rx: Option<Receiver<NowPlaying>>,
    /// (is_workspace_center, token)
    observers: Vec<(bool, Token)>,
    modes_at: Option<Instant>,
}

impl Media {
    /// Main thread. Event-driven: no polling while nothing plays. Nothing runs until `set_enabled(true)`.
    pub fn new(waker: Waker) -> Media {
        Media { waker, enabled: false, state: NowPlaying::default(), dirty: false, tx: None, rx: None, observers: Vec::new(), modes_at: None }
    }

    /// Drain background results; true if `state()` changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = std::mem::take(&mut self.dirty);
        if let Some(rx) = &self.rx {
            let mut last = None;
            while let Ok(s) = rx.try_recv() { last = Some(s); }
            if let Some(s) = last {
                if s != self.state { self.state = s; changed = true; }
            }
        }
        changed
    }

    pub fn state(&self) -> &NowPlaying { &self.state }

    pub fn command(&mut self, c: Cmd) {
        let src = self.state.source;
        if src == Source::None { return; }
        // Optimistic update so the UI reacts immediately; the player's notification corrects it.
        let now = now_unix();
        match c {
            Cmd::PlayPause => {
                if self.state.playing { self.state.position = extrapolate(&self.state, now); }
                self.state.playing = !self.state.playing;
                self.state.position_at = now;
                self.dirty = true;
            }
            Cmd::Seek(p) => {
                self.state.position = p.max(0.0);
                self.state.position_at = now;
                self.dirty = true;
            }
            Cmd::Shuffle => { self.state.shuffle = !self.state.shuffle; self.dirty = true; }
            Cmd::Repeat => {
                // Spotify only has on/off; Music cycles off -> all -> one
                self.state.repeat = match (src, self.state.repeat) { (Source::Spotify, 0) => 1, (Source::Spotify, _) => 0, (_, r) => (r + 1) % 3 };
                self.dirty = true;
            }
            _ => {}
        }
        if let Some(tx) = &self.tx { let _ = tx.send(Work::Cmd(c, src)); }
    }

    /// The Now Playing tab was opened: reread shuffle/repeat (they can change inside the player),
    /// at most every 30 s. One short osascript, only if the player is running.
    pub fn refresh_modes(&mut self) {
        let src = self.state.source;
        if src == Source::None { return; }
        let now = Instant::now();
        if self.modes_at.map(|t| now.duration_since(t) < Duration::from_secs(30)).unwrap_or(false) { return; }
        self.modes_at = Some(now);
        if let Some(tx) = &self.tx { let _ = tx.send(Work::Modes(src)); }
    }

    /// Bring the player app forward.
    pub fn open_player(&self) {
        let id = bundle_of(self.state.source).unwrap_or(MUSIC_ID);
        let id = id.to_string();
        std::thread::spawn(move || { let _ = Command::new("/usr/bin/open").args(["-b", &id]).status(); });
    }

    pub fn set_enabled(&mut self, on: bool) {
        if on == self.enabled { return; }
        self.enabled = on;
        if on {
            let (tx, wrx) = channel::<Work>();
            let (rtx, rx) = channel::<NowPlaying>();

            let center = NSDistributedNotificationCenter::defaultCenter();
            let queue = NSOperationQueue::mainQueue();
            for (name, src) in [("com.apple.Music.playerInfo", Source::Music), ("com.spotify.client.PlaybackStateChanged", Source::Spotify)] {
                let t = tx.clone();
                let block = RcBlock::new(move |n: std::ptr::NonNull<NSNotification>| {
                    let n = unsafe { n.as_ref() };
                    let info = parse_info(n);
                    let _ = t.send(Work::Info(src, info));
                });
                let nm = NSString::from_str(name);
                let tok = unsafe { center.addObserverForName_object_queue_usingBlock(Some(&nm), None, Some(&queue), &block) };
                self.observers.push((false, tok));
            }
            // A player quitting doesn't reliably say "stopped"; watch for termination.
            {
                let t = tx.clone();
                let block = RcBlock::new(move |n: std::ptr::NonNull<NSNotification>| {
                    let n = unsafe { n.as_ref() };
                    let Some(ui) = n.userInfo() else { return };
                    let key: &NSString = unsafe { NSWorkspaceApplicationKey };
                    let Some(obj) = ui.objectForKey(key) else { return };
                    let Some(app) = obj.downcast_ref::<NSRunningApplication>() else { return };
                    let Some(id) = (unsafe { app.bundleIdentifier() }) else { return };
                    let id = id.to_string();
                    if id == MUSIC_ID { let _ = t.send(Work::Quit(Source::Music)); }
                    else if id == SPOTIFY_ID { let _ = t.send(Work::Quit(Source::Spotify)); }
                });
                let ws = NSWorkspace::sharedWorkspace();
                let nc = unsafe { ws.notificationCenter() };
                let name: &NSString = unsafe { NSWorkspaceDidTerminateApplicationNotification };
                let tok = unsafe { nc.addObserverForName_object_queue_usingBlock(Some(name), None, Some(&queue), &block) };
                self.observers.push((true, tok));
            }

            let waker = self.waker.clone();
            let _ = std::thread::Builder::new().name("media".into()).spawn(move || worker(wrx, rtx, waker));
            let _ = tx.send(Work::Initial);
            self.tx = Some(tx);
            self.rx = Some(rx);
        } else {
            for (ws, tok) in self.observers.drain(..) {
                unsafe {
                    if ws { NSWorkspace::sharedWorkspace().notificationCenter().removeObserver(tok.as_ref()); }
                    else { NSDistributedNotificationCenter::defaultCenter().removeObserver(tok.as_ref()); }
                }
            }
            if let Some(tx) = self.tx.take() { let _ = tx.send(Work::Stop); }
            self.rx = None;
            if self.state != NowPlaying::default() { self.state = NowPlaying::default(); self.dirty = true; }
        }
    }
}

fn extrapolate(s: &NowPlaying, now: f64) -> f64 {
    let p = if s.playing { s.position + (now - s.position_at).max(0.0) } else { s.position };
    if s.duration > 0.0 { p.min(s.duration) } else { p }
}

// ------------------------------------------------------------------------------------------------
// Notification parsing (runs on the main thread inside the observer block; tiny)
// ------------------------------------------------------------------------------------------------

#[derive(Default, Debug)]
struct Info {
    state: String,
    title: String,
    artist: String,
    album: String,
    /// seconds
    duration: f64,
    pos: Option<f64>,
    track_id: String,
}

fn get_obj(d: &NSDictionary, key: &str) -> Option<Retained<AnyObject>> {
    let k = NSString::from_str(key);
    d.objectForKey(&k)
}
fn get_str(d: &NSDictionary, key: &str) -> String {
    get_obj(d, key)
        .and_then(|o| o.downcast_ref::<NSString>().map(|s| s.to_string()))
        .unwrap_or_default()
}
fn get_num(d: &NSDictionary, key: &str) -> Option<f64> {
    let o = get_obj(d, key)?;
    if let Some(n) = o.downcast_ref::<NSNumber>() { return Some(n.doubleValue()); }
    o.downcast_ref::<NSString>().and_then(|s| s.to_string().trim().parse().ok())
}

fn parse_info(n: &NSNotification) -> Info {
    let Some(ui) = (unsafe { n.userInfo() }) else { return Info { state: "stopped".into(), ..Default::default() } };
    let ui: &NSDictionary = &ui;
    let mut i = Info {
        state: get_str(ui, "Player State").to_lowercase(),
        title: get_str(ui, "Name"),
        artist: get_str(ui, "Artist"),
        album: get_str(ui, "Album"),
        track_id: get_str(ui, "Track ID"),
        ..Default::default()
    };
    // Music: "Total Time" (ms). Spotify: "Duration" (ms).
    i.duration = get_num(ui, "Total Time").or_else(|| get_num(ui, "Duration")).map(|ms| ms / 1000.0).unwrap_or(0.0);
    // Spotify only: "Playback Position" (seconds).
    i.pos = get_num(ui, "Playback Position");
    i
}

// ------------------------------------------------------------------------------------------------
// Worker thread
// ------------------------------------------------------------------------------------------------

enum Work {
    Info(Source, Info),
    Cmd(Cmd, Source),
    Modes(Source),
    Quit(Source),
    Initial,
    Stop,
}

#[derive(Default, Clone)]
struct Src {
    shuffle: bool,
    repeat: u8,
    modes_known: bool,
    playing: bool,
    /// has a track and isn't stopped
    active: bool,
    title: String,
    artist: String,
    album: String,
    duration: f64,
    position: f64,
    position_at: f64,
    key: String,
    art: Option<String>,
    art_gen: u64,
    seq: u64,
}

struct Worker {
    out: Sender<NowPlaying>,
    waker: Waker,
    srcs: HashMap<u8, Src>,
    seq: u64,
    last_art: (Option<String>, u64),
    art_ver: u64,
    last: NowPlaying,
    art_dir: PathBuf,
}

fn idx(s: Source) -> u8 { match s { Source::Music => 1, Source::Spotify => 2, Source::None => 0 } }

fn worker(rx: Receiver<Work>, out: Sender<NowPlaying>, waker: Waker) {
    let mut w = Worker {
        out, waker, srcs: HashMap::new(), seq: 0, last_art: (None, 0), art_ver: 0, last: NowPlaying::default(),
        art_dir: cache_dir(),
    };
    while let Ok(job) = rx.recv() {
        // Long-lived thread: drain autoreleased Cocoa objects per job, or they pile up until exit.
        let stop = objc2::rc::autoreleasepool(|_| w.job(job));
        if stop { return; }
    }
}

impl Worker {
    /// Runs one job; true = stop the worker.
    fn job(&mut self, job: Work) -> bool {
        let w = self;
        match job {
            Work::Stop => return true,
            Work::Initial => {
                for s in [Source::Music, Source::Spotify] {
                    if !running(s) { continue; }
                    if let Some(info) = initial_query(s) { w.handle_info(s, info, true); }
                }
            }
            Work::Info(s, info) => w.handle_info(s, info, false),
            Work::Quit(s) => {
                w.srcs.insert(idx(s), Src::default());
                w.emit();
            }
            Work::Cmd(c, s) => w.handle_cmd(c, s),
            Work::Modes(s) => { w.read_modes(s); w.emit(); }
        }
        false
    }
}

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("HOME").map(PathBuf::from).map(|h| h.join("Library/Caches/DynamicIsland"));
    let dir = base.unwrap_or_else(|| std::env::temp_dir().join("DynamicIsland"));
    if std::fs::create_dir_all(&dir).is_err() { return std::env::temp_dir(); }
    dir
}

impl Worker {
    fn handle_info(&mut self, s: Source, info: Info, from_initial: bool) {
        let now = now_unix();
        self.seq += 1;
        let seq = self.seq;
        let prev = self.srcs.get(&idx(s)).cloned().unwrap_or_default();
        let stopped = info.state.contains("stop") || (info.title.is_empty() && !from_initial);
        if stopped || info.state.is_empty() && info.title.is_empty() {
            self.srcs.insert(idx(s), Src { art_gen: prev.art_gen, seq, ..Default::default() });
            self.emit();
            return;
        }
        let key = format!("{}|{}|{}|{}", info.track_id, info.title, info.artist, info.album);
        let changed = key != prev.key;
        let playing = info.state.contains("play");
        // Position: Spotify and the initial query supply it; Music needs a query (only if running).
        // Same track (pause/resume): extrapolate instead of spawning osascript. Query only on a track
        // change, or if the extrapolation runs past the end (track restarted / repeat).
        let pos = match info.pos {
            Some(p) => p,
            None => {
                let guess = if prev.playing { prev.position + (now - prev.position_at).max(0.0) } else { prev.position };
                let plausible = prev.active && prev.position_at > 0.0 && (info.duration <= 0.0 || guess < info.duration - 0.5);
                if !changed && plausible { guess }
                else if running(s) { query_position(s).unwrap_or(if changed { 0.0 } else { prev.position }) }
                else { 0.0 }
            }
        };
        let src = Src {
            playing, active: true, title: info.title, artist: info.artist, album: info.album,
            duration: info.duration, position: pos, position_at: now, key: key.clone(),
            art: if changed { None } else { prev.art.clone() }, art_gen: prev.art_gen, seq,
            shuffle: prev.shuffle, repeat: prev.repeat, modes_known: prev.modes_known,
        };
        // Same artwork source for the same track: if the art was lost (fetch failed), don't retry per notification.
        self.srcs.insert(idx(s), src);
        self.emit();
        if changed {
            let art = fetch_art(s, &self.art_dir);
            if let Some(cur) = self.srcs.get_mut(&idx(s)) {
                if cur.key == key {
                    cur.art = art;
                    cur.art_gen += 1;
                }
            }
            self.read_modes(s);
            self.emit();
        }
    }

    fn read_modes(&mut self, s: Source) {
        if !running(s) { return; }
        let Some((sh, rp)) = query_modes(s) else { return };
        if let Some(cur) = self.srcs.get_mut(&idx(s)) { cur.shuffle = sh; cur.repeat = rp; cur.modes_known = true; }
    }

    fn handle_cmd(&mut self, c: Cmd, s: Source) {
        if !running(s) { return; }
        let app = match bundle_of(s) { Some(a) => a, None => return };
        let now = now_unix();
        let script = match c {
            Cmd::PlayPause => format!("tell application id \"{app}\" to playpause"),
            Cmd::Next => format!("tell application id \"{app}\" to next track"),
            Cmd::Previous => format!("tell application id \"{app}\" to previous track"),
            Cmd::Seek(p) => format!("tell application id \"{app}\" to set player position to {:.2}", p.max(0.0)),
            Cmd::Shuffle if s == Source::Spotify => format!("tell application id \"{app}\" to set shuffling to not shuffling"),
            Cmd::Shuffle => format!("tell application id \"{app}\" to set shuffle enabled to not shuffle enabled"),
            Cmd::Repeat if s == Source::Spotify => format!("tell application id \"{app}\" to set repeating to not repeating"),
            Cmd::Repeat => format!("tell application id \"{app}\"\nif song repeat is off then\nset song repeat to all\nelse if song repeat is all then\nset song repeat to one\nelse\nset song repeat to off\nend if\nend tell"),
        };
        match c {
            Cmd::PlayPause => if let Some(src) = self.srcs.get_mut(&idx(s)) {
                if src.playing && src.position_at > 0.0 { src.position += (now - src.position_at).max(0.0); }
                src.playing = !src.playing;
                src.position_at = now;
            },
            Cmd::Seek(p) => if let Some(src) = self.srcs.get_mut(&idx(s)) { src.position = p.max(0.0); src.position_at = now; },
            _ => {}
        }
        run_osa(&script);
        // Music reports the old value for a moment after a change: read back after it settles,
        // or the readback would undo the (correct) optimistic flip in the UI
        if matches!(c, Cmd::Shuffle | Cmd::Repeat) { std::thread::sleep(Duration::from_millis(500)); self.read_modes(s); }
        self.emit();
    }

    /// Merge both sources: Playing wins, else the most recently updated one with a track, else None.
    fn emit(&mut self) {
        let mut best: Option<(Source, &Src)> = None;
        for (s, key) in [(Source::Music, 1u8), (Source::Spotify, 2u8)] {
            let Some(src) = self.srcs.get(&key) else { continue };
            if !src.active { continue; }
            best = match best {
                None => Some((s, src)),
                Some((bs, b)) => {
                    let better = (src.playing && !b.playing) || (src.playing == b.playing && src.seq > b.seq);
                    if better { Some((s, src)) } else { Some((bs, b)) }
                }
            };
        }
        let np = match best {
            None => NowPlaying { art_version: self.art_ver, ..Default::default() },
            Some((s, src)) => {
                let art_key = (src.art.clone(), src.art_gen);
                if art_key != self.last_art { self.art_ver += 1; self.last_art = art_key; }
                NowPlaying {
                    source: s, playing: src.playing, title: src.title.clone(), artist: src.artist.clone(),
                    album: src.album.clone(), duration: src.duration, position: src.position,
                    position_at: src.position_at, art_path: src.art.clone(), art_version: self.art_ver,
                    shuffle: src.shuffle, repeat: src.repeat, modes_known: src.modes_known,
                }
            }
        };
        if np != self.last {
            self.last = np.clone();
            if self.out.send(np).is_ok() { self.waker.wake(); }
        }
    }
}

// ------------------------------------------------------------------------------------------------
// AppleScript / process helpers (worker thread only)
// ------------------------------------------------------------------------------------------------

fn running(s: Source) -> bool {
    let Some(id) = bundle_of(s) else { return false };
    let id = NSString::from_str(id);
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&id).count() > 0
}

/// Runs `osascript -e script`, returns trimmed stdout on success. Killed after 30 s.
fn run_osa(script: &str) -> Option<String> {
    run_capture("/usr/bin/osascript", &["-e", script], Duration::from_secs(30))
}

fn run_capture(bin: &str, args: &[&str], limit: Duration) -> Option<String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let mut child = Command::new(bin).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    // Block on the pipe (no polling); a parked watchdog kills the child only if it overruns `limit`.
    let pid = child.id() as i32;
    let done = Arc::new(AtomicBool::new(false));
    let d = done.clone();
    let start = Instant::now();
    let dog = std::thread::spawn(move || {
        while !d.load(Ordering::Acquire) {
            let left = limit.saturating_sub(start.elapsed());
            if left.is_zero() { unsafe { libc::kill(pid, libc::SIGKILL); } return; }
            std::thread::park_timeout(left);
        }
    });
    let mut out = String::new();
    if let Some(mut so) = child.stdout.take() { let _ = std::io::Read::read_to_string(&mut so, &mut out); }
    let st = child.wait();
    done.store(true, Ordering::Release);
    dog.thread().unpark();
    match st { Ok(st) if st.success() => Some(out.trim().to_string()), _ => None }
}

fn parse_f(s: &str) -> Option<f64> { s.trim().replace(',', ".").parse().ok() }

fn query_position(s: Source) -> Option<f64> {
    let app = bundle_of(s)?;
    parse_f(&run_osa(&format!("tell application id \"{app}\" to return player position"))?)
}

/// State + current track + position for a player that is already running.
fn initial_query(s: Source) -> Option<Info> {
    let app = bundle_of(s)?;
    // Music reports duration in seconds, Spotify in milliseconds.
    let script = format!(
        "tell application id \"{app}\"\n\
         try\n\
         if player state is stopped then return \"stopped\"\n\
         set t to current track\n\
         return (player state as text) & \"|||\" & (name of t) & \"|||\" & (artist of t) & \"|||\" & (album of t) & \"|||\" & (duration of t) & \"|||\" & (player position)\n\
         on error\n\
         return \"stopped\"\n\
         end try\n\
         end tell");
    let out = run_osa(&script)?;
    let parts: Vec<&str> = out.split("|||").collect();
    if parts.len() < 6 { return Some(Info { state: "stopped".into(), ..Default::default() }); }
    let dur = parse_f(parts[4]).unwrap_or(0.0);
    Some(Info {
        state: parts[0].trim().to_lowercase(),
        title: parts[1].to_string(),
        artist: parts[2].to_string(),
        album: parts[3].to_string(),
        duration: if s == Source::Spotify { dur / 1000.0 } else { dur },
        pos: parse_f(parts[5]),
        track_id: String::new(),
    })
}

/// (shuffle, repeat 0 off / 1 all / 2 one). Spotify's repeat is on/off (-> all).
fn query_modes(s: Source) -> Option<(bool, u8)> {
    let app = bundle_of(s)?;
    let script = if s == Source::Spotify {
        format!("tell application id \"{app}\" to return (shuffling as text) & \",\" & (repeating as text)")
    } else {
        format!("tell application id \"{app}\" to return (shuffle enabled as text) & \",\" & (song repeat as text)")
    };
    let out = run_osa(&script)?;
    let (a, b) = out.split_once(',')?;
    let rp = match b.trim() { "all" | "true" => 1, "one" => 2, _ => 0 };
    Some((a.trim() == "true", rp))
}

/// Writes the current track's artwork to disk and returns its path. Only called on track change.
fn fetch_art(s: Source, dir: &std::path::Path) -> Option<String> {
    if !running(s) { return None; }
    let app = bundle_of(s)?;
    let name = if s == Source::Music { "music-art" } else { "spotify-art" };
    let final_path = dir.join(name);
    let tmp = dir.join(format!("{name}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    let tmp_s = tmp.to_str()?;
    match s {
        Source::Music => {
            let script = format!(
                "tell application id \"{app}\"\n\
                 set d to raw data of artwork 1 of current track\n\
                 end tell\n\
                 set f to open for access POSIX file \"{tmp_s}\" with write permission\n\
                 try\n\
                 set eof of f to 0\n\
                 write d to f\n\
                 end try\n\
                 close access f");
            run_osa(&script)?;
        }
        Source::Spotify => {
            let url = run_osa(&format!("tell application id \"{app}\" to return artwork url of current track"))?;
            if !url.starts_with("http") { return None; }
            run_capture("/usr/bin/curl", &["-s", "-m", "5", "-f", "-o", tmp_s, &url], Duration::from_secs(8))?;
        }
        Source::None => return None,
    }
    let ok = std::fs::metadata(&tmp).map(|m| m.len() > 0).unwrap_or(false);
    if !ok { let _ = std::fs::remove_file(&tmp); return None; }
    std::fs::rename(&tmp, &final_path).ok()?;
    final_path.to_str().map(|p| p.to_string())
}
