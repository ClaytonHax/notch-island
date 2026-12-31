//! Sparkle-style self-updater.
//!
//! Checks GitHub releases in the background. When a newer version exists the island drops a
//! little "Update available" prompt (Update / Skip). Skipped versions stay installable from the
//! panel (an update badge in the right ear) and from Settings.
//!
//! Everything slow (curl, ditto, codesign, the bundle swap) runs on one worker thread that blocks on
//! an mpsc channel with `recv_timeout` until the next scheduled check. Zero polling while idle.
//! Results go back over a second channel followed by `waker.wake()`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::pacer::Waker;

const API: &str = "https://api.github.com/repos/ClaytonHax/notch-island/releases/latest";
const BUNDLE_ID: &str = "com.clayton.dynamicisland";
/// Local signing identity made by `scripts/make_signing_cert.sh` (only on machines that build from source).
const DEV_IDENTITY: &str = "Dynamic Island Dev";
const FIRST_CHECK: Duration = Duration::from_secs(10);
const EVERY: Duration = Duration::from_secs(6 * 3600);

#[derive(Clone, PartialEq, Debug)]
pub enum State {
    /// Nothing known yet, or the check is off.
    Idle,
    Checking,
    UpToDate,
    /// A newer version is out. `skipped`: the user said "Skip" for this version (don't prompt again).
    Available { version: String, notes: String, skipped: bool },
    /// 0..1
    Downloading(f64),
    /// Swapping the app bundle; the app relaunches itself right after.
    Installing,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
struct Release { version: String, notes: String, url: String, size: u64 }

enum Cmd { Check { user: bool }, Install { url: String, size: u64 } }

enum Msg {
    /// `None` = up to date. `Err` = couldn't check. `user`: the user asked for it.
    Checked { res: Result<Option<Release>, String>, skipped: bool, user: bool },
    Progress(State),
    /// The new bundle is in place and the relauncher is running: quit now.
    Quit,
}

pub struct Updater {
    state: State,
    /// State to fall back to when an automatic or user check fails.
    before_check: State,
    release: Option<Release>,
    quit: bool,
    tx: Sender<Cmd>,
    rx: Receiver<Msg>,
}

impl Updater {
    pub fn new(waker: Waker) -> Updater {
        let (ctx, crx) = channel::<Cmd>();
        let (mtx, mrx) = channel::<Msg>();
        std::thread::Builder::new().name("updater".into()).spawn(move || worker(crx, mtx, waker)).ok();
        Updater { state: State::Idle, before_check: State::Idle, release: None, quit: false, tx: ctx, rx: mrx }
    }

    /// Drain background results; true if `state()` changed.
    pub fn poll(&mut self) -> bool {
        let old = self.state.clone();
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Quit => self.quit = true,
                Msg::Progress(s) => self.state = s,
                Msg::Checked { res, skipped, user } => {
                    // Never clobber a running install with a check result.
                    if matches!(self.state, State::Downloading(_) | State::Installing) { continue; }
                    match res {
                        Ok(None) => { self.release = None; self.state = State::UpToDate; }
                        Ok(Some(r)) => {
                            self.state = State::Available { version: r.version.clone(), notes: r.notes.clone(), skipped };
                            self.release = Some(r);
                        }
                        Err(e) => {
                            // A failed background check stays quiet; only a user-requested one reports.
                            self.state = if user { State::Failed(e) } else if self.state == State::Checking { self.before_check.clone() } else { self.state.clone() };
                        }
                    }
                }
            }
        }
        self.quit || self.state != old
    }

    pub fn state(&self) -> &State { &self.state }

    /// True once the new bundle is in place: the lead cleans up and terminates the app.
    pub fn should_quit(&self) -> bool { self.quit }

    /// Check now (Settings button). Automatic checks happen at launch (+10 s) and every 6 h.
    pub fn check_now(&mut self) {
        if matches!(self.state, State::Checking | State::Downloading(_) | State::Installing) { return; }
        self.before_check = self.state.clone();
        self.state = State::Checking;
        let _ = self.tx.send(Cmd::Check { user: true });
    }

    /// Download, verify, replace the running .app and relaunch.
    pub fn install(&mut self) {
        if matches!(self.state, State::Downloading(_) | State::Installing) { return; }
        let Some(r) = self.release.clone() else { return };
        if bundle_path().is_none() {
            self.state = State::Failed("Running from a dev build. Install from the release instead.".into());
            return;
        }
        self.state = State::Downloading(0.0);
        let _ = self.tx.send(Cmd::Install { url: r.url, size: r.size });
    }

    /// Remember this version as skipped: no more prompts for it, still installable from the panel.
    pub fn skip(&mut self) {
        if let State::Available { version, skipped, .. } = &mut self.state {
            *skipped = true;
            let v = version.clone();
            store(|m| { m.insert("skipped".into(), v.into()); });
        }
    }

    pub fn current_version() -> &'static str { env!("CARGO_PKG_VERSION") }

    /// One line for the Settings card.
    pub fn status_line(&self) -> String {
        let v = Self::current_version();
        match &self.state {
            State::Idle => format!("Notch Island {v}"),
            State::Checking => "Checking…".into(),
            State::UpToDate => format!("Notch Island {v} · up to date"),
            State::Available { version, .. } => format!("Version {version} is available"),
            State::Downloading(f) => format!("Downloading… {}%", (f.clamp(0.0, 1.0) * 100.0).round() as u32),
            State::Installing => "Installing…".into(),
            State::Failed(m) => m.clone(),
        }
    }
}

// ---------------------------------------------------------------- persistence

static FILE_LOCK: Mutex<()> = Mutex::new(());

fn state_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join("Library/Application Support/DynamicIsland/updater.json")
}

fn load() -> serde_json::Map<String, serde_json::Value> {
    std::fs::read_to_string(state_path()).ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn store(f: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>)) {
    let _g = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut m = load();
    f(&mut m);
    let p = state_path();
    if let Some(d) = p.parent() { let _ = std::fs::create_dir_all(d); }
    let _ = std::fs::write(p, serde_json::Value::Object(m).to_string());
}

// ---------------------------------------------------------------- worker

fn worker(rx: Receiver<Cmd>, tx: Sender<Msg>, waker: Waker) {
    let send = |m: Msg| { let _ = tx.send(m); waker.wake(); };
    let mut next = Instant::now() + FIRST_CHECK;
    loop {
        let wait = next.saturating_duration_since(Instant::now());
        let cmd = match rx.recv_timeout(wait) {
            Ok(c) => c,
            Err(RecvTimeoutError::Timeout) => Cmd::Check { user: false },
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match cmd {
            Cmd::Check { user } => {
                next = Instant::now() + EVERY;
                let res = check();
                if !user { crate::packs::refresh_background(); } // app packs ride along with the periodic check
                store(|m| { m.insert("last_check".into(), now_unix().into()); });
                let skipped = match &res {
                    Ok(Some(r)) => {
                        let sk = load().get("skipped").and_then(|v| v.as_str().map(String::from));
                        sk.map(|s| !is_newer(&r.version, &s)).unwrap_or(false)
                    }
                    _ => false,
                };
                send(Msg::Checked { res, skipped, user });
            }
            Cmd::Install { url, size } => {
                match do_install(&url, size, |s| send(Msg::Progress(s))) {
                    Ok(()) => send(Msg::Quit),
                    Err(e) => send(Msg::Progress(State::Failed(e))),
                }
            }
        }
    }
}

fn now_unix() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

fn check() -> Result<Option<Release>, String> {
    let out = Command::new("/usr/bin/curl")
        .args(["-fsSL", "-m", "15", "-H", "Accept: application/vnd.github+json", "-A", "NotchIsland-Updater", API])
        .stdin(Stdio::null()).stderr(Stdio::null()).output()
        .map_err(|_| "Couldn't check for updates.".to_string())?;
    if !out.status.success() { return Err("Couldn't reach GitHub.".into()); }
    let body = String::from_utf8_lossy(&out.stdout);
    parse_release(&body, env!("CARGO_PKG_VERSION"))
}

/// Parse the GitHub "latest release" JSON. `Ok(None)` when it isn't newer than `current`.
fn parse_release(json: &str, current: &str) -> Result<Option<Release>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| "Unexpected reply from GitHub.".to_string())?;
    let tag = v["tag_name"].as_str().ok_or("Unexpected reply from GitHub.")?;
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    if !is_newer(&version, current) { return Ok(None); }
    let asset = v["assets"].as_array()
        .and_then(|a| a.iter().find(|a| a["name"].as_str() == Some("NotchIsland.zip")))
        .ok_or("The release has no download.")?;
    let url = asset["browser_download_url"].as_str().ok_or("The release has no download.")?.to_string();
    let size = asset["size"].as_u64().unwrap_or(0);
    Ok(Some(Release { version, notes: plain_notes(v["body"].as_str().unwrap_or("")), url, size }))
}

fn semver(s: &str) -> Vec<u64> {
    s.trim_start_matches(['v', 'V']).split(['-', '+']).next().unwrap_or("")
        .split('.').map(|p| p.trim().parse::<u64>().unwrap_or(0)).collect()
}

fn is_newer(a: &str, b: &str) -> bool {
    let (mut x, mut y) = (semver(a), semver(b));
    let n = x.len().max(y.len());
    x.resize(n, 0); y.resize(n, 0);
    x > y
}

/// Markdown -> one short plain-text line (first ~200 chars, code blocks dropped).
fn plain_notes(md: &str) -> String {
    let mut out = String::new();
    let mut fenced = false;
    for line in md.lines() {
        let t = line.trim();
        if t.starts_with("```") { fenced = !fenced; continue; }
        if fenced || t.is_empty() { continue; }
        let t = t.trim_start_matches('#').trim_start_matches(['-', '*', '•']).trim();
        let t: String = t.chars().filter(|c| !matches!(c, '*' | '`' | '_')).collect();
        if t.is_empty() { continue; }
        if !out.is_empty() { out.push_str(" · "); }
        out.push_str(&t);
        if out.chars().count() > 200 { break; }
    }
    if out.chars().count() > 200 {
        let mut s: String = out.chars().take(199).collect();
        s.push('…');
        return s;
    }
    out
}

// ---------------------------------------------------------------- install

/// The running `.app` bundle (None for a bare dev binary).
fn bundle_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().find(|p| p.extension().map(|e| e == "app").unwrap_or(false)).map(Path::to_path_buf)
}

fn run(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status().map(|s| s.success()).unwrap_or(false)
}

fn do_install(url: &str, size: u64, progress: impl Fn(State)) -> Result<(), String> {
    let app = bundle_path().ok_or("Running from a dev build. Install from the release instead.")?;
    let tmp = std::env::temp_dir().join(format!("notch-island-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|_| "Couldn't create a temporary folder.".to_string())?;
    let r = install_inner(&app, &tmp, url, size, &progress);
    let _ = std::fs::remove_dir_all(&tmp);
    r
}

fn install_inner(app: &Path, tmp: &Path, url: &str, size: u64, progress: &impl Fn(State)) -> Result<(), String> {
    // 1. download, reporting progress from the growing file
    let zip = tmp.join("NotchIsland.zip");
    let mut child = Command::new("/usr/bin/curl")
        .args(["-fL", "-m", "600", "-s", "-o"]).arg(&zip).arg(url)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().map_err(|_| "Couldn't start the download.".to_string())?;
    let mut last = -1.0;
    let ok = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.success(),
            Ok(None) => {}
            Err(_) => break false,
        }
        if size > 0 {
            let got = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
            let f = (got as f64 / size as f64).min(0.99);
            if (f - last).abs() >= 0.005 { last = f; progress(State::Downloading(f)); }
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    if !ok { return Err("The download failed. Check your connection.".into()); }
    progress(State::Downloading(1.0));

    // 2. unpack + verify
    progress(State::Installing);
    let out = tmp.join("out");
    let _ = std::fs::create_dir_all(&out);
    if !run("/usr/bin/ditto", &["-x", "-k", &zip.to_string_lossy(), &out.to_string_lossy()]) {
        return Err("The download was damaged.".into());
    }
    let new_app = std::fs::read_dir(&out).map_err(|_| "The download was damaged.".to_string())?
        .filter_map(|e| e.ok()).map(|e| e.path())
        .find(|p| p.extension().map(|e| e == "app").unwrap_or(false))
        .ok_or("The download has no app inside.")?;
    let id = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", "Print :CFBundleIdentifier"]).arg(new_app.join("Contents/Info.plist"))
        .stdin(Stdio::null()).stderr(Stdio::null()).output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if id != BUNDLE_ID { return Err("The download isn't Notch Island.".into()); }
    if !run("/usr/bin/codesign", &["--verify", "--deep", &new_app.to_string_lossy()]) {
        return Err("The update failed its signature check.".into());
    }
    run("/usr/bin/xattr", &["-dr", "com.apple.quarantine", &new_app.to_string_lossy()]);
    // Releases are ad-hoc signed, and macOS ties permissions to the signature. On a Mac that has the local
    // signing identity, re-sign so Accessibility / Screen Recording survive the update. Best effort.
    if run("/usr/bin/security", &["find-certificate", "-c", DEV_IDENTITY]) {
        run("/usr/bin/codesign", &["--force", "--deep", "--sign", DEV_IDENTITY, "--identifier", BUNDLE_ID, &new_app.to_string_lossy()]);
        if !run("/usr/bin/codesign", &["--verify", "--deep", &new_app.to_string_lossy()]) {
            return Err("Couldn't sign the update.".into());
        }
    }

    // 3. swap the bundle: stage beside the old one (same volume), rename old -> backup, new -> place
    let parent = app.parent().ok_or("Couldn't find the install folder.")?;
    let name = app.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Dynamic Island.app".into());
    let staged = parent.join(format!(".{name}.new"));
    let backup = parent.join(format!(".{name}.old"));
    let _ = std::fs::remove_dir_all(&staged);
    let _ = std::fs::remove_dir_all(&backup);
    let perm = "Couldn't replace the app. Is its folder writable?";
    if !run("/usr/bin/ditto", &[&new_app.to_string_lossy(), &staged.to_string_lossy()]) {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(perm.into());
    }
    if std::fs::rename(app, &backup).is_err() {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(perm.into());
    }
    if std::fs::rename(&staged, app).is_err() {
        // roll back
        let _ = std::fs::rename(&backup, app);
        let _ = std::fs::remove_dir_all(&staged);
        return Err(perm.into());
    }
    let _ = std::fs::remove_dir_all(&backup);

    // 4. relaunch once this process is gone
    use std::os::unix::process::CommandExt;
    let _ = Command::new("/bin/sh")
        .args(["-c", "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; sleep 0.5; /usr/bin/open \"$0\" --args --background"])
        .arg(app).arg(std::process::id().to_string())
        .process_group(0)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_numerically() {
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("v0.5.0", "0.4.1"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.4.0", "0.4.0"));
        assert!(!is_newer("0.4.0", "0.4.1"));
        assert!(!is_newer("0.4.0", "v0.4"));
        assert!(is_newer("0.5.0-beta", "0.4.9"));
    }

    #[test]
    fn parses_release() {
        let j = r###"{"tag_name":"v0.6.0","body":"## New\n- **Fast** thing\n```\ncurl x\n```\n- Other","assets":[{"name":"x.zip"},{"name":"NotchIsland.zip","browser_download_url":"https://e/x.zip","size":123}]}"###;
        let r = parse_release(j, "0.5.0").unwrap().unwrap();
        assert_eq!(r.version, "0.6.0");
        assert_eq!(r.size, 123);
        assert_eq!(r.url, "https://e/x.zip");
        assert_eq!(r.notes, "New · Fast thing · Other");
        assert_eq!(parse_release(j, "0.6.0").unwrap(), None);
        assert!(parse_release("nope", "0.1.0").is_err());
    }

    #[test]
    fn notes_truncate() {
        let long = "word ".repeat(100);
        assert!(plain_notes(&long).chars().count() <= 200);
    }
}
