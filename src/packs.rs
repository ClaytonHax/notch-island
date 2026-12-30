//! App packs: per-app features that are downloaded on demand (see apps/SCHEMA.md), plus the generic
//! features every custom app gets (menu commands, windows, recent documents).
//!
//! Nothing here polls or runs on a timer. All work happens on short-lived background threads that are
//! started by a user action (opening the panel on an app, pressing a row/button) or by the updater's
//! existing 6-hourly check, and every result wakes the main thread through the pacer `Waker`.

use crate::apps::{self, AppId};
use crate::pacer::Waker;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_app_kit::NSRunningApplication;
use objc2_foundation::*;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const DEFAULT_BASE: &str = "https://raw.githubusercontent.com/ClaytonHax/notch-island/main/apps";
/// Where packs come from. `NI_PACKS_BASE=file:///path/to/repo/apps` tests unpublished packs (curl reads file:// too).
const CMDS_TTL: Duration = Duration::from_secs(120);
fn base_url() -> String { std::env::var("NI_PACKS_BASE").unwrap_or_else(|_| DEFAULT_BASE.into()) }
const TIMEOUT: Duration = Duration::from_secs(4);
pub const MAX_ROWS: usize = 4;

pub type Fields = HashMap<String, String>;

// ---------------------------------------------------------------------------------------------
// Global plumbing: results from background threads, the waker, the index
// ---------------------------------------------------------------------------------------------

pub enum Ev {
    Generic { key: String, data: Generic },
    Commands { key: String, pid: i32, cmds: Vec<Cmd> },
    Source { key: String, name: String, res: Result<Vec<Fields>, String> },
    /// Pack files for `key` were installed or updated.
    Installed { key: String },
    /// The cached index changed.
    Index,
    Notice(String),
    /// One of your own tab commands finished.
    Ran { key: String, status: String },
}

static EVENTS: Mutex<Vec<Ev>> = Mutex::new(Vec::new());
static WAKER: OnceLock<Waker> = OnceLock::new();
static WANTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
static INDEX: Mutex<Option<HashMap<String, IndexEntry>>> = Mutex::new(None);
static INSTALL_LOCK: Mutex<()> = Mutex::new(());

fn emit(e: Ev) {
    EVENTS.lock().unwrap().push(e);
    if let Some(w) = WAKER.get() { w.wake(); }
}

fn root() -> PathBuf { crate::settings::support_dir().join("apps") }

/// Pack folder name for a key: bundle id for apps, `web-<slug>` for web entries.
pub fn dir_for(key: &str) -> Option<String> {
    let d = if let Some(b) = key.strip_prefix("app:") { b.to_string() } else if let Some(s) = key.strip_prefix("web:") { format!("web-{s}") } else { return None };
    if safe_name(&d) { Some(d) } else { None }
}

fn safe_name(s: &str) -> bool {
    !s.is_empty() && s.len() < 120 && !s.starts_with('.') && !s.contains("..")
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-+@".contains(c))
}

// ---------------------------------------------------------------------------------------------
// Index
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct IndexEntry { pub dir: String, pub version: u64, pub files: Vec<(String, String)> }

pub fn parse_index(s: &str) -> Option<HashMap<String, IndexEntry>> {
    let v: serde_json::Value = serde_json::from_str(s).ok()?;
    if v.get("schema")?.as_u64()? != 1 { return None; }
    let mut out = HashMap::new();
    for (key, e) in v.get("packs")?.as_object()? {
        let dir = e.get("dir")?.as_str()?.to_string();
        if !safe_name(&dir) { continue; }
        let version = e.get("version")?.as_u64()?;
        let mut files = Vec::new();
        for (f, h) in e.get("files")?.as_object()? {
            let h = h.as_str()?.to_ascii_lowercase();
            if !safe_name(f) || h.len() != 64 || !h.chars().all(|c| c.is_ascii_hexdigit()) { files.clear(); break; }
            files.push((f.clone(), h));
        }
        if files.is_empty() || !files.iter().any(|f| f.0 == "app.json") { continue; }
        out.insert(key.clone(), IndexEntry { dir, version, files });
    }
    Some(out)
}

fn load_cached_index() {
    if let Ok(s) = std::fs::read_to_string(root().join("index.json")) {
        if let Some(i) = parse_index(&s) { *INDEX.lock().unwrap() = Some(i); }
    }
}

fn curl(url: &str, out: &Path) -> bool {
    Command::new("/usr/bin/curl").args(["-fsSL", "-m", "20", "-A", "NotchIsland-Packs", "-o"]).arg(out).arg(url)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Downloads the index and caches it. Blocking: call from a background thread.
pub fn fetch_index() -> bool {
    let dir = root();
    let _ = std::fs::create_dir_all(&dir);
    let tmp = dir.join("index.download");
    let ok = curl(&format!("{}/index.json", base_url()), &tmp);
    let text = if ok { std::fs::read_to_string(&tmp).ok() } else { None };
    let _ = std::fs::remove_file(&tmp);
    let Some(text) = text else { return false };
    let Some(idx) = parse_index(&text) else { return false };
    let changed = INDEX.lock().unwrap().as_ref() != Some(&idx);
    if write_atomic(&dir.join("index.json"), text.as_bytes()).is_err() { return false; }
    *INDEX.lock().unwrap() = Some(idx);
    if changed { emit(Ev::Index); }
    true
}

pub fn has_pack(key: &str) -> bool { INDEX.lock().unwrap().as_ref().map(|i| i.contains_key(key)).unwrap_or(false) }

fn installed_version(dir: &str) -> Option<u64> {
    let s = std::fs::read_to_string(root().join(dir).join("app.json")).ok()?;
    serde_json::from_str::<serde_json::Value>(&s).ok()?.get("version")?.as_u64()
}

/// Installs or updates the pack for `key` if the index has a newer one. Ok(true) if files changed.
fn install(key: &str) -> Result<bool, String> {
    let _g = INSTALL_LOCK.lock().unwrap();
    let Some(e) = INDEX.lock().unwrap().as_ref().and_then(|i| i.get(key).cloned()) else { return Ok(false) };
    if installed_version(&e.dir).map(|v| v >= e.version).unwrap_or(false) { return Ok(false); }
    let base = root();
    let staging = base.join(format!(".{}.new", e.dir));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let fail = |m: String| { let _ = std::fs::remove_dir_all(&staging); Err(m) };
    for (f, sha) in &e.files {
        let dest = staging.join(f);
        if !curl(&format!("{}/{}/{f}", base_url(), e.dir), &dest) { return fail(format!("couldn't download {f}")); }
        let bytes = std::fs::read(&dest).map_err(|e| e.to_string())?;
        if sha256_hex(&bytes) != *sha { return fail(format!("{f} failed verification")); }
    }
    let man = std::fs::read_to_string(staging.join("app.json")).map_err(|e| e.to_string())?;
    match parse_manifest(&man, staging.clone()) {
        Ok(m) if m.key == key => {}
        _ => return fail("invalid app.json".into()),
    }
    let dest = base.join(&e.dir);
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&staging, &dest).map_err(|e| e.to_string())?;
    Ok(true)
}

fn ensure_all(keys: &[String]) {
    for k in keys {
        if let Ok(true) = install(k) { emit(Ev::Installed { key: k.clone() }); }
    }
}

/// Called from the updater's periodic check (already on a background thread).
pub fn refresh_background() {
    let keys = WANTED.lock().unwrap().clone();
    if keys.is_empty() { return; }
    if fetch_index() { ensure_all(&keys); }
}

// ---------------------------------------------------------------------------------------------
// sha256 (small, no dependency)
// ---------------------------------------------------------------------------------------------

pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 { msg.push(0); }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 { w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]); }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7].wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [t1.wrapping_add(t2), v[0], v[1], v[2], v[3].wrapping_add(t1), v[4], v[5], v[6]];
        }
        for i in 0..8 { h[i] = h[i].wrapping_add(v[i]); }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

// ---------------------------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct StatusSpec { pub source: Option<String>, pub text: String }
#[derive(Clone, Debug)]
pub struct FieldSpec { pub placeholder: String, pub action: String }
#[derive(Clone, Debug)]
pub struct ButtonSpec { pub label: String, pub action: String }
#[derive(Clone, Debug)]
pub struct ListSpec { pub source: String, pub title: String, pub subtitle: String, pub detail: String, pub icon: String, pub on_click: String, pub empty: String }
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScriptKind { Jxa, AppleScript, Shell }
#[derive(Clone, Debug)]
pub struct SourceSpec { pub kind: ScriptKind, pub file: String, pub ttl: u64 }
#[derive(Clone, Debug)]
pub enum ActionSpec {
    Url(String),
    Script { kind: ScriptKind, file: String, args: Vec<String> },
    Menu(Vec<String>),
    Keys(String),
    Open,
}
#[derive(Clone, Debug)]
pub struct Manifest {
    pub key: String,
    pub version: u64,
    pub status: Option<StatusSpec>,
    pub field: Option<FieldSpec>,
    pub buttons: Vec<ButtonSpec>,
    pub list: Option<ListSpec>,
    pub sources: HashMap<String, SourceSpec>,
    pub actions: HashMap<String, ActionSpec>,
    pub dir: PathBuf,
}

fn script_of(v: &serde_json::Value) -> Option<(ScriptKind, String)> {
    for (k, kind) in [("jxa", ScriptKind::Jxa), ("applescript", ScriptKind::AppleScript), ("shell", ScriptKind::Shell)] {
        if let Some(f) = v.get(k).and_then(|f| f.as_str()) { return if safe_name(f) { Some((kind, f.to_string())) } else { None }; }
    }
    None
}

pub fn parse_manifest(json: &str, dir: PathBuf) -> Result<Manifest, String> {
    use serde_json::Value;
    let v: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    if v.get("schema").and_then(|s| s.as_u64()) != Some(1) { return Err("unsupported schema".into()); }
    let s = |x: &Value, k: &str| x.get(k).and_then(|y| y.as_str()).unwrap_or("").to_string();
    let key = s(&v, "key");
    if key.is_empty() { return Err("no key".into()); }
    let version = v.get("version").and_then(|x| x.as_u64()).unwrap_or(0);
    let status = v.get("status").and_then(|st| {
        if let Some(t) = st.as_str() { return Some(StatusSpec { source: None, text: t.to_string() }); }
        let source = st.get("source").and_then(|x| x.as_str()).map(String::from);
        let text = s(st, "text");
        if source.is_none() && text.is_empty() { None } else { Some(StatusSpec { source, text }) }
    });
    let field = v.get("field").and_then(|f| { let a = s(f, "action"); if a.is_empty() { None } else { Some(FieldSpec { placeholder: s(f, "placeholder"), action: a }) } });
    let buttons = v.get("buttons").and_then(|b| b.as_array()).map(|b| b.iter().filter_map(|x| {
        let (l, a) = (s(x, "label"), s(x, "action"));
        if l.is_empty() || a.is_empty() { None } else { Some(ButtonSpec { label: l, action: a }) }
    }).take(3).collect()).unwrap_or_default();
    let list = v.get("list").and_then(|l| {
        let source = s(l, "source");
        if source.is_empty() { return None; }
        Some(ListSpec { source, title: s(l, "title"), subtitle: s(l, "subtitle"), detail: s(l, "detail"), icon: s(l, "icon"), on_click: s(l, "on_click"), empty: s(l, "empty") })
    });
    let mut sources = HashMap::new();
    if let Some(o) = v.get("sources").and_then(|x| x.as_object()) {
        for (name, sp) in o {
            if let Some((kind, file)) = script_of(sp) {
                sources.insert(name.clone(), SourceSpec { kind, file, ttl: sp.get("ttl").and_then(|t| t.as_u64()).unwrap_or(20) });
            }
        }
    }
    let mut actions = HashMap::new();
    if let Some(o) = v.get("actions").and_then(|x| x.as_object()) {
        for (name, a) in o {
            let spec = if let Some(u) = a.get("url").and_then(|u| u.as_str()) { ActionSpec::Url(u.to_string()) }
                else if let Some((kind, file)) = script_of(a) {
                    let args = a.get("args").and_then(|x| x.as_array()).map(|x| x.iter().filter_map(|y| y.as_str().map(String::from)).collect()).unwrap_or_default();
                    ActionSpec::Script { kind, file, args }
                }
                else if let Some(m) = a.get("menu").and_then(|m| m.as_array()) { ActionSpec::Menu(m.iter().filter_map(|y| y.as_str().map(String::from)).collect()) }
                else if let Some(k) = a.get("keys").and_then(|k| k.as_str()) { ActionSpec::Keys(k.to_string()) }
                else if a.get("open").is_some() { ActionSpec::Open }
                else { continue };
            actions.insert(name.clone(), spec);
        }
    }
    Ok(Manifest { key, version, status, field, buttons, list, sources, actions, dir })
}

/// `{name}` substitution. Unknown names become empty. With `encode`, values are percent-encoded (URLs).
pub fn subst(t: &str, get: &dyn Fn(&str) -> Option<String>, encode: bool) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('}') {
            Some(j) if after[..j].chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) && j > 0 => {
                let v = get(&after[..j]).unwrap_or_default();
                if encode { out.push_str(&apps::encode(&v)); } else { out.push_str(&v); }
                rest = &after[j + 1..];
            }
            _ => { out.push('{'); rest = after; }
        }
    }
    out.push_str(rest);
    out
}

pub fn fill(t: &str, fields: &Fields) -> String { subst(t, &|k| fields.get(k).cloned(), false) }

// ---------------------------------------------------------------------------------------------
// Running scripts
// ---------------------------------------------------------------------------------------------

fn first_line(s: &str) -> String { s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(140).collect() }

fn run_cmd(mut cmd: Command, timeout: Duration) -> Result<String, String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let (so, se) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let rd = |mut r: Box<dyn Read + Send>| std::thread::spawn(move || { let mut v = Vec::new(); let _ = (&mut r).take(1 << 20).read_to_end(&mut v); v });
    let (t1, t2) = (rd(Box::new(so)), rd(Box::new(se)));
    // block in wait() (no polling); a parked watchdog kills the child only if it overruns
    let pid = child.id() as i32;
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let killed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (d, k) = (done.clone(), killed.clone());
    let dog = std::thread::spawn(move || {
        let end = Instant::now() + timeout;
        while !d.load(std::sync::atomic::Ordering::SeqCst) {
            let now = Instant::now();
            if now >= end { k.store(true, std::sync::atomic::Ordering::SeqCst); unsafe { libc::kill(pid, libc::SIGKILL); } return; }
            std::thread::park_timeout(end - now);
        }
    });
    let status = child.wait();
    done.store(true, std::sync::atomic::Ordering::SeqCst);
    dog.thread().unpark();
    let _ = dog.join();
    if killed.load(std::sync::atomic::Ordering::SeqCst) { return Err("Timed out".into()); }
    let status = status.map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&t1.join().unwrap_or_default()).to_string();
    let err = String::from_utf8_lossy(&t2.join().unwrap_or_default()).to_string();
    if status.success() { Ok(out) } else { Err(match first_line(&err) { e if e.is_empty() => "Script failed".into(), e => e }) }
}

fn shell_to_log(run: &str, log: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::OpenOptionsExt;
    let out = std::fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(log)?;
    let path = format!("/opt/homebrew/bin:/usr/local/bin:{}", std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".into()));
    Ok(Command::new("/bin/zsh").args(["-lc", run]).env("PATH", path).stdin(Stdio::null())
        .stdout(out.try_clone()?).stderr(out).status()?.success())
}

fn script_cmd(dir: &Path, kind: ScriptKind, file: &str, args: &[String]) -> Command {
    let path = dir.join(file);
    let mut c = match kind {
        ScriptKind::Jxa => { let mut c = Command::new("/usr/bin/osascript"); c.args(["-l", "JavaScript"]).arg(path); c }
        ScriptKind::AppleScript => { let mut c = Command::new("/usr/bin/osascript"); c.arg(path); c }
        ScriptKind::Shell => { let mut c = Command::new("/bin/sh"); c.arg(path); c }
    };
    c.args(args).current_dir(dir);
    c
}

pub fn parse_rows(out: &str) -> Result<Vec<Fields>, String> {
    let v: serde_json::Value = serde_json::from_str(out.trim()).map_err(|_| "Bad output".to_string())?;
    let arr = match &v { serde_json::Value::Array(a) => a.clone(), serde_json::Value::Object(_) => vec![v.clone()], _ => return Err("Bad output".into()) };
    Ok(arr.iter().take(50).filter_map(|o| o.as_object()).map(|o| {
        o.iter().map(|(k, x)| (k.clone(), match x {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Null => String::new(),
            other => other.to_string(),
        })).collect()
    }).collect())
}

fn run_source(m: &Manifest, name: &str) -> Result<Vec<Fields>, String> {
    let s = m.sources.get(name).ok_or("no such source")?;
    parse_rows(&run_cmd(script_cmd(&m.dir, s.kind, &s.file, &[]), TIMEOUT)?)
}

// ---------------------------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------------------------

pub fn parse_keys(s: &str) -> Option<(u16, u64)> {
    let mut flags = 0u64;
    let mut code = None;
    for part in s.to_lowercase().split('+') {
        match part.trim() {
            "cmd" | "command" => flags |= 0x0010_0000,
            "shift" => flags |= 0x0002_0000,
            "ctrl" | "control" => flags |= 0x0004_0000,
            "alt" | "opt" | "option" => flags |= 0x0008_0000,
            k => code = Some(match k {
                "a" => 0, "s" => 1, "d" => 2, "f" => 3, "h" => 4, "g" => 5, "z" => 6, "x" => 7, "c" => 8, "v" => 9, "b" => 11, "q" => 12, "w" => 13, "e" => 14, "r" => 15,
                "y" => 16, "t" => 17, "1" => 18, "2" => 19, "3" => 20, "4" => 21, "6" => 22, "5" => 23, "=" => 24, "9" => 25, "7" => 26, "-" => 27, "8" => 28, "0" => 29,
                "]" => 30, "o" => 31, "u" => 32, "[" => 33, "i" => 34, "p" => 35, "return" | "enter" => 36, "l" => 37, "j" => 38, "'" => 39, "k" => 40, ";" => 41,
                "\\" => 42, "," => 43, "/" => 44, "n" => 45, "m" => 46, "." => 47, "tab" => 48, "space" => 49, "`" => 50, "delete" | "backspace" => 51, "esc" | "escape" => 53,
                "left" => 123, "right" => 124, "down" => 125, "up" => 126,
                "f1" => 122, "f2" => 120, "f3" => 99, "f4" => 118, "f5" => 96, "f6" => 97, "f7" => 98, "f8" => 100, "f9" => 101, "f10" => 109, "f11" => 103, "f12" => 111,
                _ => return None,
            }),
        }
    }
    code.map(|c| (c, flags))
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGEventCreateKeyboardEvent(source: *const c_void, keycode: u16, down: bool) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> *const c_void;
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> *const c_void;
    fn AXUIElementCopyAttributeValue(el: *const c_void, attr: *const c_void, out: *mut *const c_void) -> i32;
    fn AXUIElementSetAttributeValue(el: *const c_void, attr: *const c_void, value: *const c_void) -> i32;
    fn AXUIElementPerformAction(el: *const c_void, action: *const c_void) -> i32;
    fn AXUIElementSetMessagingTimeout(el: *const c_void, secs: f32) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(p: *const c_void);
    fn CFRetain(p: *const c_void) -> *const c_void;
    fn CFGetTypeID(p: *const c_void) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFArrayGetCount(a: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(a: *const c_void, i: isize) -> *const c_void;
    fn CFBooleanGetValue(b: *const c_void) -> bool;
    static kCFBooleanTrue: *const c_void;
    static kCFBooleanFalse: *const c_void;
}

fn post_key(code: u16, flags: u64) {
    unsafe {
        for down in [true, false] {
            let e = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
            if e.is_null() { return; }
            CGEventSetFlags(e, flags);
            CGEventPost(0, e);
            CFRelease(e);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Accessibility helpers
// ---------------------------------------------------------------------------------------------

/// An owned CoreFoundation reference.
struct Cf(*const c_void);
impl Drop for Cf { fn drop(&mut self) { if !self.0.is_null() { unsafe { CFRelease(self.0) } } } }

fn ax_app(pid: i32) -> Option<Cf> {
    let p = unsafe { AXUIElementCreateApplication(pid) };
    if p.is_null() { return None; }
    unsafe { AXUIElementSetMessagingTimeout(p, 1.5); }
    Some(Cf(p))
}
fn ax_attr(el: &Cf, name: &str) -> Option<Cf> {
    let n = NSString::from_str(name);
    let mut out: *const c_void = std::ptr::null();
    let e = unsafe { AXUIElementCopyAttributeValue(el.0, &*n as *const NSString as *const c_void, &mut out) };
    if e != 0 || out.is_null() { None } else { Some(Cf(out)) }
}
fn ax_str(el: &Cf, name: &str) -> Option<String> {
    let v = ax_attr(el, name)?;
    unsafe { if CFGetTypeID(v.0) != CFStringGetTypeID() { return None; } Some((*(v.0 as *const NSString)).to_string()) }
}
fn ax_bool(el: &Cf, name: &str) -> Option<bool> {
    let v = ax_attr(el, name)?;
    unsafe { if CFGetTypeID(v.0) != CFBooleanGetTypeID() { return None; } Some(CFBooleanGetValue(v.0)) }
}
fn ax_list(el: &Cf, name: &str) -> Vec<Cf> {
    let Some(v) = ax_attr(el, name) else { return Vec::new() };
    unsafe {
        if CFGetTypeID(v.0) != CFArrayGetTypeID() { return Vec::new(); }
        (0..CFArrayGetCount(v.0)).map(|i| Cf(CFRetain(CFArrayGetValueAtIndex(v.0, i)))).collect()
    }
}
fn ax_set(el: &Cf, name: &str, val: bool) -> bool {
    let n = NSString::from_str(name);
    unsafe { AXUIElementSetAttributeValue(el.0, &*n as *const NSString as *const c_void, if val { kCFBooleanTrue } else { kCFBooleanFalse }) == 0 }
}
fn ax_perform(el: &Cf, action: &str) -> bool {
    let n = NSString::from_str(action);
    unsafe { AXUIElementPerformAction(el.0, &*n as *const NSString as *const c_void) == 0 }
}
fn trusted() -> bool { unsafe { AXIsProcessTrusted() } }

/// Brings the app forward (no Launch Services round trip).
fn activate(app: &Cf) { ax_set(app, "AXFrontmost", true); }

#[derive(Clone, Debug)]
pub struct Cmd { pub title: String, pub path: Vec<String> }

fn walk_menu(items: Vec<Cf>, path: &[String], out: &mut Vec<Cmd>, skip: &HashSet<String>, depth: usize, deadline: Instant) {
    for it in items {
        if out.len() >= 300 || Instant::now() > deadline { return; }
        let title = ax_str(&it, "AXTitle").unwrap_or_default().trim().to_string();
        if title.is_empty() { continue; }
        let kids = ax_list(&it, "AXChildren");
        let mut p = path.to_vec();
        p.push(title.clone());
        if let Some(menu) = kids.first() {
            if depth < 4 { walk_menu(ax_list(menu, "AXChildren"), &p, out, skip, depth + 1, deadline); }
        } else if ax_bool(&it, "AXEnabled").unwrap_or(true) && !(path.first().map(|s| s == "Window").unwrap_or(false) && skip.contains(&title)) {
            out.push(Cmd { title, path: p });
        }
    }
}

/// Every menu command (`only` = None), or just one top-level menu's. Each AX call is served by the
/// app's own main thread, so the full walk is done only when the user actually searches commands.
fn menu_commands(app: &Cf, win_titles: &HashSet<String>, only: Option<&str>) -> Vec<Cmd> {
    let mut out = Vec::new();
    let Some(bar) = ax_attr(app, "AXMenuBar") else { return out };
    let deadline = Instant::now() + Duration::from_millis(2500);
    for (i, top) in ax_list(&bar, "AXChildren").into_iter().enumerate() {
        let t = ax_str(&top, "AXTitle").unwrap_or_default();
        if i == 0 && (t == "Apple" || t.is_empty()) { continue; }
        if t.is_empty() { continue; }
        if only.map(|o| o != t).unwrap_or(false) { continue; }
        if let Some(menu) = ax_list(&top, "AXChildren").first() {
            walk_menu(ax_list(menu, "AXChildren"), &[t], &mut out, win_titles, 1, deadline);
        }
    }
    out
}

/// Finds the menu item by walking titles, then presses it.
fn press_menu(app: &Cf, path: &[String]) -> bool {
    let Some(bar) = ax_attr(app, "AXMenuBar") else { return false };
    let mut level = ax_list(&bar, "AXChildren");
    for (i, want) in path.iter().enumerate() {
        let Some(item) = level.into_iter().find(|it| ax_str(it, "AXTitle").map(|t| t.trim() == want).unwrap_or(false)) else { return false };
        if i + 1 == path.len() { return ax_perform(&item, "AXPress"); }
        let kids = ax_list(&item, "AXChildren");
        let Some(menu) = kids.first() else { return false };
        level = ax_list(menu, "AXChildren");
    }
    false
}

// ---------------------------------------------------------------------------------------------
// Generic per-app data
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Win { pub title: String }
#[derive(Clone, Debug)]
pub struct Doc { pub name: String, pub dir: String, pub path: String }

#[derive(Clone, Default, Debug)]
pub struct Generic {
    pub windows: Vec<Win>,
    pub commands: Vec<Cmd>,
    pub docs: Vec<Doc>,
    /// File-menu "New…" item, if any.
    pub new_item: Option<Vec<String>>,
    pub ax: bool,
}

fn windows_ax(app: &Cf) -> Vec<Win> {
    ax_list(app, "AXWindows").iter().map(|w| {
        let t = ax_str(w, "AXTitle").unwrap_or_default();
        Win { title: if t.is_empty() { "Window".into() } else { t } }
    }).collect()
}

/// On-screen windows of a process via CGWindowList (no titles unless Screen Recording is on).
/// The app owning the topmost normal window on screen that isn't ours: the app the user was in
/// before clicking into the island. (CGWindowList is ordered front to back; no Screen Recording needed for owner/layer.)
pub fn front_other_app() -> Option<i32> {
    let me = std::process::id() as i32;
    unsafe {
        let raw = CGWindowListCopyWindowInfo(1 | 16, 0);
        if raw.is_null() { return None; }
        let arr: Retained<NSArray<AnyObject>> = Retained::from_raw(raw as *mut NSArray<AnyObject>)?;
        for d in arr.iter() {
            let is_dict: bool = msg_send![&*d, isKindOfClass: class!(NSDictionary)];
            if !is_dict { continue; }
            let get = |k: &str| -> Option<Retained<AnyObject>> { msg_send![&*d, objectForKey: &*NSString::from_str(k)] };
            let Some(p) = get("kCGWindowOwnerPID") else { continue };
            let p: i32 = msg_send![&*p, intValue];
            let layer: i32 = get("kCGWindowLayer").map(|l| msg_send![&*l, intValue]).unwrap_or(-1);
            let alpha: f64 = get("kCGWindowAlpha").map(|a| msg_send![&*a, doubleValue]).unwrap_or(1.0);
            if p == me || layer != 0 || alpha <= 0.0 { continue; }
            return Some(p);
        }
    }
    None
}

fn windows_cg(pid: i32) -> Vec<Win> {
    let mut out = Vec::new();
    unsafe {
        let raw = CGWindowListCopyWindowInfo(1 | 16, 0);
        if raw.is_null() { return out; }
        let arr: Retained<NSArray<AnyObject>> = Retained::from_raw(raw as *mut NSArray<AnyObject>).unwrap();
        for d in arr.iter() {
            let is_dict: bool = msg_send![&*d, isKindOfClass: class!(NSDictionary)];
            if !is_dict { continue; }
            let get = |k: &str| -> Option<Retained<AnyObject>> { msg_send![&*d, objectForKey: &*NSString::from_str(k)] };
            let Some(p) = get("kCGWindowOwnerPID") else { continue };
            let p: i32 = msg_send![&*p, intValue];
            let layer: i32 = get("kCGWindowLayer").map(|l| msg_send![&*l, intValue]).unwrap_or(0);
            if p != pid || layer != 0 { continue; }
            let name = get("kCGWindowName").map(|n| { let s: Retained<NSString> = msg_send![&*n, description]; s.to_string() }).unwrap_or_default();
            out.push(Win { title: if name.is_empty() { "Window".into() } else { name } });
        }
    }
    out
}

/// What opening the panel reads: windows, the File menu (for "New") and recent documents. Cheap.
fn gather(bundle: &str, pid: Option<i32>) -> Generic {
    let mut g = Generic::default();
    if let Some(pid) = pid {
        g.ax = trusted();
        if g.ax {
            if let Some(app) = ax_app(pid) {
                g.windows = windows_ax(&app);
                let titles: HashSet<String> = g.windows.iter().map(|w| w.title.clone()).collect();
                g.commands = menu_commands(&app, &titles, Some("File"));
                g.new_item = g.commands.iter().find(|c| c.path.first().map(|f| f == "File").unwrap_or(false) && c.title.starts_with("New")).map(|c| c.path.clone());
            }
        }
        if g.windows.is_empty() { g.windows = windows_cg(pid); }
    }
    g.docs = recent_docs(bundle);
    g
}

/// The full command list, for command search.
fn all_commands(pid: i32) -> Vec<Cmd> {
    if !trusted() { return Vec::new(); }
    let Some(app) = ax_app(pid) else { return Vec::new() };
    let titles: HashSet<String> = windows_ax(&app).into_iter().map(|w| w.title).collect();
    menu_commands(&app, &titles, None)
}

/// Recent documents from the shared-file-list archive for this app.
fn recent_docs(bundle: &str) -> Vec<Doc> {
    let home = std::env::var("HOME").unwrap_or_default();
    let base = PathBuf::from(home).join("Library/Application Support/com.apple.sharedfilelist/com.apple.LSSharedFileList.ApplicationRecentDocuments");
    let lower = bundle.to_lowercase();
    let Some(file) = ["sfl4", "sfl3"].iter().map(|e| base.join(format!("{lower}.{e}"))).find(|f| f.exists()) else { return Vec::new() };
    // unarchiving + resolving bookmarks isn't free: redo it only when the list file changed
    let mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
    static DOCS: Mutex<Option<HashMap<PathBuf, (Option<std::time::SystemTime>, Vec<Doc>)>>> = Mutex::new(None);
    if let Some((t, d)) = DOCS.lock().unwrap().get_or_insert_with(HashMap::new).get(&file) { if *t == mtime { return d.clone(); } }
    let docs = read_recent(&file);
    DOCS.lock().unwrap().get_or_insert_with(HashMap::new).insert(file, (mtime, docs.clone()));
    docs
}

fn read_recent(file: &Path) -> Vec<Doc> {
    let Ok(bytes) = std::fs::read(file) else { return Vec::new() };
    // archives that name custom classes (old formats) would make the legacy unarchiver throw: skip them
    let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    if has(b"SFLListItem") || !has(b"NSDictionary") { return Vec::new(); }
    let mut docs: Vec<(std::time::SystemTime, Doc)> = Vec::new();
    unsafe {
        let data = NSData::with_bytes(&bytes);
        let root: Option<Retained<AnyObject>> = msg_send![class!(NSKeyedUnarchiver), unarchiveObjectWithData: &*data];
        let Some(root) = root else { return Vec::new() };
        let is_dict: bool = msg_send![&*root, isKindOfClass: class!(NSDictionary)];
        if !is_dict { return Vec::new(); }
        let items: Option<Retained<AnyObject>> = msg_send![&*root, objectForKey: &*NSString::from_str("items")];
        let Some(items) = items else { return Vec::new() };
        let is_arr: bool = msg_send![&*items, isKindOfClass: class!(NSArray)];
        if !is_arr { return Vec::new(); }
        let n: usize = msg_send![&*items, count];
        for i in 0..n.min(20) {
            let it: Retained<AnyObject> = msg_send![&*items, objectAtIndex: i];
            let is_dict: bool = msg_send![&*it, isKindOfClass: class!(NSDictionary)];
            if !is_dict { continue; }
            let bm: Option<Retained<AnyObject>> = msg_send![&*it, objectForKey: &*NSString::from_str("Bookmark")];
            let Some(bm) = bm else { continue };
            let is_data: bool = msg_send![&*bm, isKindOfClass: class!(NSData)];
            if !is_data { continue; }
            let url: Option<Retained<NSURL>> = msg_send![class!(NSURL), URLByResolvingBookmarkData: &*bm, options: 0x300usize,
                relativeToURL: std::ptr::null::<AnyObject>(), bookmarkDataIsStale: std::ptr::null_mut::<Bool>(), error: std::ptr::null_mut::<*mut AnyObject>()];
            let Some(path) = url.and_then(|u| u.path()).map(|p| p.to_string()) else { continue };
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let p = Path::new(&path);
            let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let dir = p.parent().and_then(|d| d.file_name()).map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            docs.push((meta.modified().unwrap_or(std::time::UNIX_EPOCH), Doc { name, dir, path }));
        }
    }
    docs.sort_by(|a, b| b.0.cmp(&a.0));
    docs.into_iter().map(|d| d.1).take(crate::settings::LayoutPrefs::MAX_ROWS).collect()
}

pub fn running_pid(bundle: &str) -> Option<i32> {
    unsafe {
        let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(bundle));
        apps.iter().find(|a| !a.isTerminated()).map(|a| a.processIdentifier())
    }
}

/// Ranks `title` against what was typed: higher is better, None when it doesn't match.
pub fn score(q: &str, title: &str) -> Option<u32> {
    let q = q.trim().to_lowercase();
    if q.is_empty() { return Some(0); }
    let t = title.to_lowercase();
    if t == q { return Some(1000); }
    if t.starts_with(&q) { return Some(900); }
    let words: Vec<&str> = t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.iter().any(|w| w.starts_with(&q)) { return Some(800); }
    if t.contains(&q) { return Some(600); }
    let qw: Vec<&str> = q.split_whitespace().collect();
    if qw.len() > 1 && qw.iter().all(|x| words.iter().any(|w| w.starts_with(x))) { return Some(500); }
    let mut it = t.chars();
    if q.chars().filter(|c| !c.is_whitespace()).all(|c| it.any(|x| x == c)) { return Some(200); }
    None
}

// ---------------------------------------------------------------------------------------------
// Main-thread state
// ---------------------------------------------------------------------------------------------

pub struct SrcData { pub rows: Vec<Fields>, pub at: Instant, pub err: Option<String> }

#[derive(Default)]
pub struct Panel {
    pub running: bool,
    pub generic: Generic,
    pub loaded: bool,
    generic_at: Option<Instant>,
    generic_busy: bool,
    /// Full menu-command list: when it was read and from which process.
    cmds_full: Option<(Instant, i32)>,
    cmds_busy: bool,
    sources: HashMap<String, SrcData>,
    busy: HashSet<String>,
}

pub struct Packs {
    manifests: HashMap<String, Option<Arc<Manifest>>>,
    panels: HashMap<String, Panel>,
    /// Bumped whenever anything a panel shows may have changed.
    pub gen: u64,
    tried: HashMap<String, Instant>,
    present: HashSet<String>,
    synced: HashSet<String>,
    notice: Option<String>,
    /// Your own tab commands: key -> (status line, still running).
    ran: HashMap<String, (String, bool)>,
}

impl Packs {
    pub fn new(waker: Waker) -> Packs {
        let _ = WAKER.set(waker);
        load_cached_index();
        Packs { manifests: HashMap::new(), panels: HashMap::new(), gen: 1, tried: HashMap::new(), present: HashSet::new(), synced: HashSet::new(), notice: None, ran: HashMap::new() }
    }

    /// The custom apps that are in the island now (all of them, on or off) and the ones that are on.
    /// New ones get their pack installed (and the index refreshed); removed ones lose their pack folder.
    pub fn sync_apps(&mut self, all: &[&str], enabled: &[&str]) {
        *WANTED.lock().unwrap() = enabled.iter().map(|s| s.to_string()).collect();
        for k in self.present.clone() {
            if !all.contains(&k.as_str()) {
                self.present.remove(&k);
                self.synced.remove(&k);
                self.manifests.remove(&k);
                self.panels.remove(&k);
                if let Some(d) = dir_for(&k) { let _ = std::fs::remove_dir_all(root().join(d)); }
            }
        }
        for k in all { self.present.insert(k.to_string()); }
        let fresh: Vec<String> = enabled.iter().filter(|k| self.synced.insert(k.to_string())).map(|k| k.to_string()).collect();
        if !fresh.is_empty() {
            std::thread::Builder::new().name("packs-install".into()).spawn(move || { fetch_index(); ensure_all(&fresh); }).ok();
        }
    }

    /// Drains results from background threads. True if anything changed.
    pub fn poll(&mut self) -> bool {
        let evs: Vec<Ev> = std::mem::take(&mut *EVENTS.lock().unwrap());
        if evs.is_empty() { return false; }
        for e in evs {
            match e {
                Ev::Generic { key, mut data } => {
                    let p = self.panels.entry(key).or_default();
                    // keep a full command list read recently (the light refresh only reads the File menu)
                    if p.cmds_full.is_some() { data.commands = std::mem::take(&mut p.generic.commands); }
                    p.generic = data; p.generic_busy = false; p.generic_at = Some(Instant::now()); p.loaded = true;
                }
                Ev::Commands { key, pid, cmds } => {
                    let p = self.panels.entry(key).or_default();
                    p.cmds_busy = false;
                    p.cmds_full = Some((Instant::now(), pid));
                    p.generic.commands = cmds;
                }
                Ev::Source { key, name, res } => {
                    let p = self.panels.entry(key).or_default();
                    p.busy.remove(&name);
                    let (rows, err) = match res { Ok(r) => (r, None), Err(e) => (Vec::new(), Some(e)) };
                    p.sources.insert(name, SrcData { rows, at: Instant::now(), err });
                }
                Ev::Installed { key } => { self.manifests.remove(&key); self.tried.remove(&key); }
                Ev::Index => {}
                Ev::Notice(n) => self.notice = Some(n),
                Ev::Ran { key, status } => { self.ran.insert(key, (status, false)); }
            }
        }
        self.gen += 1;
        true
    }

    pub fn command_status(&self, key: &str) -> Option<&str> { self.ran.get(key).map(|r| r.0.as_str()) }

    /// Runs one of your own tab commands as your terminal would. Ignored while one is still running
    /// for the same app. No timeout: starting a VM or containers can take a while.
    pub fn run_command(&mut self, key: &str, label: &str, run: &str) {
        if self.ran.get(key).map(|r| r.1).unwrap_or(false) { return; }
        self.ran.insert(key.to_string(), (format!("{label}…"), true));
        self.gen += 1;
        let (key, label, run) = (key.to_string(), label.to_string(), run.to_string());
        std::thread::Builder::new().name("tab-command".into()).spawn(move || {
            let log = crate::settings::support_dir().join("command.log");
            let status = match shell_to_log(&run, &log) {
                // the output can hold secrets (setup tokens), so it is only kept when something failed
                Ok(true) => { let _ = std::fs::remove_file(&log); format!("{label}: done") }
                Ok(false) => { let out = std::fs::read(&log).unwrap_or_default(); let out = String::from_utf8_lossy(&out);
                               format!("{label} failed: {}", first_line(out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(""))) }
                Err(e) => format!("{label} failed: {e}"),
            };
            emit(Ev::Ran { key, status });
        }).ok();
    }

    pub fn take_notice(&mut self) -> Option<String> { self.notice.take() }

    pub fn manifest(&mut self, key: &str) -> Option<Arc<Manifest>> {
        if !self.manifests.contains_key(key) {
            let m = dir_for(key).and_then(|d| {
                let dir = root().join(&d);
                let s = std::fs::read_to_string(dir.join("app.json")).ok()?;
                parse_manifest(&s, dir).ok().filter(|m| m.key == key).map(Arc::new)
            });
            self.manifests.insert(key.to_string(), m);
        }
        self.manifests.get(key).cloned().flatten()
    }

    /// The manifest if it has been loaded (`on_open` loads it).
    pub fn manifest_cached(&self, key: &str) -> Option<Arc<Manifest>> { self.manifests.get(key).cloned().flatten() }

    pub fn panel(&self, key: &str) -> Option<&Panel> { self.panels.get(key) }
    pub fn running(&self, key: &str) -> bool { self.panels.get(key).map(|p| p.running).unwrap_or(false) }

    /// The panel just opened on this app: refresh what it shows, off the main thread.
    pub fn on_open(&mut self, app: AppId) {
        let key = app.key().to_string();
        let bundle = app.bundle().map(String::from);
        let pid = bundle.as_deref().and_then(running_pid);
        let man = self.manifest(&key);
        // a pack that was missing (offline at first) gets another try, at most every 10 minutes
        if man.is_none() && has_pack(&key) && self.tried.get(&key).map(|t| t.elapsed() > Duration::from_secs(600)).unwrap_or(true) {
            self.tried.insert(key.clone(), Instant::now());
            let k = key.clone();
            std::thread::spawn(move || { if let Ok(true) = install(&k) { emit(Ev::Installed { key: k }); } });
        }
        let p = self.panels.entry(key.clone()).or_default();
        let was = p.running;
        p.running = pid.is_some();
        // menus change with the app's state: a command list older than 2 minutes, or from another process, is reread on the next search
        if p.cmds_full.map(|(t, q)| t.elapsed() > CMDS_TTL || Some(q) != pid).unwrap_or(false) { p.cmds_full = None; }
        if was != p.running { self.gen += 1; }
        if let Some(b) = bundle {
            if !p.generic_busy && p.generic_at.map(|t| t.elapsed() > Duration::from_secs(2)).unwrap_or(true) {
                p.generic_busy = true;
                let k = key.clone();
                std::thread::Builder::new().name("packs-generic".into()).spawn(move || { let data = gather(&b, pid); emit(Ev::Generic { key: k, data }); }).ok();
            }
        }
        let Some(m) = man else { return };
        let mut names: Vec<String> = Vec::new();
        if let Some(l) = &m.list { names.push(l.source.clone()); }
        if let Some(s) = m.status.as_ref().and_then(|s| s.source.clone()) { names.push(s); }
        names.dedup();
        for name in names {
            let Some(spec) = m.sources.get(&name) else { continue };
            let fresh = p.sources.get(&name).map(|d| d.at.elapsed() < Duration::from_secs(spec.ttl)).unwrap_or(false);
            if fresh || !p.busy.insert(name.clone()) { continue; }
            let (m, k) = (m.clone(), key.clone());
            std::thread::Builder::new().name("packs-source".into()).spawn(move || { let res = run_source(&m, &name); emit(Ev::Source { key: k, name, res }); }).ok();
        }
    }

    /// The user is searching this app's commands: read its whole menu bar once (cached for `CMDS_TTL`).
    pub fn need_commands(&mut self, app: AppId) {
        let key = app.key();
        let Some(p) = self.panels.get_mut(key) else { return };
        if p.cmds_busy || p.cmds_full.is_some() || !p.running { return; }
        let Some(pid) = app.bundle().and_then(running_pid) else { return };
        p.cmds_busy = true;
        let k = key.to_string();
        std::thread::Builder::new().name("packs-menus".into()).spawn(move || { let cmds = all_commands(pid); emit(Ev::Commands { key: k, pid, cmds }); }).ok();
    }

    /// Does this pack action leave the panel open (a script whose result the list shows)?
    pub fn keeps_open(&mut self, key: &str, action: &str) -> bool {
        self.manifest(key).map(|m| matches!(m.actions.get(action), Some(ActionSpec::Script { .. }))).unwrap_or(false)
    }

    pub fn source(&self, key: &str, name: &str) -> Option<&SrcData> { self.panels.get(key).and_then(|p| p.sources.get(name)) }

    /// Runs a named pack action. `q` = the field text, `fields` = the clicked row.
    /// With `refresh`, the list/status sources are invalidated and re-run once the action finishes.
    pub fn run(&mut self, app: AppId, action: &str, q: &str, fields: &Fields, refresh: bool) {
        let Some(m) = self.manifest(app.key()) else { return };
        let Some(spec) = m.actions.get(action).cloned() else { return };
        let pid = app.bundle().and_then(running_pid);
        let (q, fields) = (q.to_string(), fields.clone());
        std::thread::Builder::new().name("packs-action".into()).spawn(move || {
            if let Err(e) = exec(app, &m, &spec, &q, &fields, pid) { emit(Ev::Notice(e)); }
            if refresh {
                let mut names: Vec<String> = m.list.iter().map(|l| l.source.clone()).chain(m.status.iter().filter_map(|s| s.source.clone())).collect();
                names.dedup();
                for name in names {
                    if m.sources.contains_key(&name) { let res = run_source(&m, &name); emit(Ev::Source { key: m.key.clone(), name, res }); }
                }
            }
        }).ok();
    }

    /// Presses a menu item by title path.
    pub fn press(&self, app: AppId, path: Vec<String>) {
        let pid = app.bundle().and_then(running_pid);
        std::thread::spawn(move || { if let Err(e) = press_path(app, pid, &path) { emit(Ev::Notice(e)); } });
    }

    /// Raises one of the app's windows.
    pub fn raise(&self, app: AppId, index: usize, title: String) {
        let pid = app.bundle().and_then(running_pid);
        std::thread::spawn(move || {
            let Some(app_el) = pid.filter(|_| trusted()).and_then(ax_app) else { apps::open_app(app); return };
            let wins = ax_list(&app_el, "AXWindows");
            let w = wins.iter().find(|w| ax_str(w, "AXTitle").map(|t| t == title || (t.is_empty() && title == "Window")).unwrap_or(false)).or_else(|| wins.get(index));
            activate(&app_el);
            if let Some(w) = w { ax_set(w, "AXMinimized", false); ax_perform(w, "AXRaise"); } else { apps::open_app(app); }
        });
    }

    /// Opens a file with the app.
    pub fn open_doc(&self, app: AppId, path: String) {
        let bundle = app.bundle().map(String::from);
        std::thread::spawn(move || {
            let mut c = Command::new("/usr/bin/open");
            if let Some(b) = bundle { c.args(["-b", &b]); }
            let _ = c.arg(path).status();
        });
    }
}

fn press_path(app: AppId, pid: Option<i32>, path: &[String]) -> Result<(), String> {
    if !trusted() { return Err("Allow Accessibility for Dynamic Island to use app commands".into()); }
    let Some(el) = pid.and_then(ax_app) else { apps::open_app(app); return Ok(()) };
    activate(&el);
    std::thread::sleep(Duration::from_millis(140));
    if press_menu(&el, path) { Ok(()) } else { Err(format!("Couldn't press {}", path.last().cloned().unwrap_or_default())) }
}

fn exec(app: AppId, m: &Manifest, spec: &ActionSpec, q: &str, fields: &Fields, pid: Option<i32>) -> Result<(), String> {
    let get = |k: &str| if k == "q" { Some(q.to_string()) } else { fields.get(k).cloned() };
    match spec {
        ActionSpec::Url(t) => {
            // a url that is entirely one row field ("{link}") is used as is, not encoded
            let tt = t.trim();
            let whole = tt.strip_prefix('{').and_then(|x| x.strip_suffix('}')).filter(|n| !n.is_empty() && !n.contains(['{', '}']) && *n != "q");
            let url = match whole { Some(n) => fields.get(n).cloned().unwrap_or_default(), None => subst(t, &get, true) };
            if url.is_empty() { return Err("Nothing to open".into()); }
            run_cmd({ let mut c = Command::new("/usr/bin/open"); c.arg(url); c }, TIMEOUT).map(|_| ())
        }
        ActionSpec::Script { kind, file, args } => {
            let args: Vec<String> = args.iter().map(|a| subst(a, &get, false)).collect();
            run_cmd(script_cmd(&m.dir, *kind, file, &args), TIMEOUT).map(|_| ())
        }
        ActionSpec::Menu(path) => press_path(app, pid, path),
        ActionSpec::Keys(k) => {
            let (code, flags) = parse_keys(k).ok_or("Bad key combination")?;
            if !trusted() { return Err("Allow Accessibility for Dynamic Island to send keys".into()); }
            let Some(el) = pid.and_then(ax_app) else { apps::open_app(app); return Ok(()) };
            activate(&el);
            std::thread::sleep(Duration::from_millis(250));
            post_key(code, flags);
            Ok(())
        }
        ActionSpec::Open => { apps::open_app(app); Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_cmd_output_and_timeout() {
        let mut c = Command::new("/bin/echo"); c.arg("hi");
        assert_eq!(run_cmd(c, Duration::from_secs(2)).unwrap().trim(), "hi");
        let t = Instant::now();
        let mut c = Command::new("/bin/sleep"); c.arg("5");
        assert_eq!(run_cmd(c, Duration::from_millis(300)).unwrap_err(), "Timed out");
        assert!(t.elapsed() < Duration::from_secs(2));
        let c = Command::new("/usr/bin/false");
        assert!(run_cmd(c, Duration::from_secs(2)).is_err());
    }

    #[test]
    fn sha() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }

    #[test]
    fn templates() {
        let mut f = Fields::new();
        f.insert("id".into(), "a b".into());
        let g = |k: &str| if k == "q" { Some("x&y".to_string()) } else { f.get(k).cloned() };
        assert_eq!(subst("https://e/?q={q}&i={id}", &g, true), "https://e/?q=x%26y&i=a%20b");
        assert_eq!(subst("{q} {id} {nope} {", &g, false), "x&y a b  {");
        assert_eq!(fill("{id}!", &f), "a b!");
    }

    #[test]
    fn manifest_and_index() {
        let j = r#"{"schema":1,"key":"app:com.apple.mail","version":3,"status":{"source":"unread","text":"{count} unread"},
          "field":{"placeholder":"Search","action":"search"},"buttons":[{"label":"New","action":"compose"}],
          "list":{"source":"recent","title":"{subject}","on_click":"open"},
          "sources":{"recent":{"jxa":"recent.js","ttl":5},"bad":{"jxa":"../x.js"}},
          "actions":{"compose":{"url":"mailto:"},"search":{"jxa":"s.js","args":["{q}"]},"m":{"menu":["File","New"]},"k":{"keys":"cmd+shift+n"},"o":{"open":true}}}"#;
        let m = parse_manifest(j, PathBuf::from("/x")).unwrap();
        assert_eq!(m.version, 3);
        assert_eq!(m.sources.len(), 1);
        assert_eq!(m.sources["recent"].ttl, 5);
        assert_eq!(m.actions.len(), 5);
        assert!(matches!(m.actions["search"], ActionSpec::Script { kind: ScriptKind::Jxa, .. }));
        let h = "a".repeat(64);
        let idx = format!(r#"{{"schema":1,"packs":{{"app:x.y":{{"dir":"x.y","version":2,"files":{{"app.json":"{h}"}}}},"app:bad":{{"dir":"../z","version":1,"files":{{"app.json":"{h}"}}}}}}}}"#);
        let i = parse_index(&idx).unwrap();
        assert_eq!(i.len(), 1);
        assert_eq!(i["app:x.y"].version, 2);
    }

    #[test]
    fn rows_keys_score() {
        let r = parse_rows(r#"[{"a":"x","n":3,"b":true,"z":null}]"#).unwrap();
        assert_eq!(r[0]["n"], "3");
        assert_eq!(r[0]["b"], "true");
        assert_eq!(r[0]["z"], "");
        assert_eq!(parse_keys("cmd+shift+n"), Some((45, 0x0010_0000 | 0x0002_0000)));
        assert!(parse_keys("cmd+bogus").is_none());
        assert!(score("new w", "New Window").unwrap() > score("nw", "New Window").unwrap());
        assert!(score("zzz", "New Window").is_none());
        assert_eq!(dir_for("web:youtube").as_deref(), Some("web-youtube"));
        assert!(dir_for("app:../x").is_none());
    }
}
