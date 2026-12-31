//! Helpers for the ask box: a key-capable panel, "does this need the screen?", screenshots.

use std::process::Command;

use objc2::rc::Retained;
use objc2::{define_class, msg_send, AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;


// ---------------------------------------------------------------------------
// A borderless panel that can still take keyboard focus (borderless windows refuse it by default)
// ---------------------------------------------------------------------------

define_class!(
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DIKeyPanel"]
    pub struct KeyPanel;

    unsafe impl NSObjectProtocol for KeyPanel {}

    impl KeyPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool { true }
    }
);

impl KeyPanel {
    pub fn new(mtm: MainThreadMarker, frame: NSRect, style: NSWindowStyleMask) -> Retained<Self> {
        unsafe {
            msg_send![Self::alloc(mtm), initWithContentRect: frame, styleMask: style,
                      backing: NSBackingStoreType::Buffered, defer: false]
        }
    }
}

// ---------------------------------------------------------------------------
// Does this message need to see the screen?
// ---------------------------------------------------------------------------

pub fn wants_screen(text: &str) -> bool {
    let t = text.to_lowercase().replace('\u{2019}', "'");
    if t.trim().is_empty() { return true; } // empty message = "look at this"
    let words: Vec<&str> = t.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|w| !w.is_empty()).collect();
    // clearly about the screen, wherever they appear
    const SCREEN: [&str; 3] = ["screen", "screenshot", "highlighted"];
    const PHRASES: [&str; 6] = ["what am i looking at", "do you see", "can you see", "look at my", "selected text", "help me with it"];
    // "this" / "these" / "here" point at the screen, unless they're about time ("this week")
    const POINTERS: [&str; 3] = ["this", "these", "here"];
    const TIMES: [&str; 13] = ["week", "weekend", "month", "year", "morning", "afternoon", "evening", "time", "summer", "winter", "spring", "autumn", "days"];
    // things on a screen: only when pointed at ("the error", "my window"), not "a chart of..."
    const THINGS: [&str; 14] = ["error", "errors", "page", "window", "tab", "chart", "graph", "diagram", "image", "picture", "photo", "bug", "popup", "dialog"];
    const DETS: [&str; 4] = ["the", "my", "that", "those"];
    // bare commands: "explain", "fix error". With a subject of their own ("explain gravity to me") they don't need it
    const VERBS: [&str; 10] = ["explain", "fix", "solve", "answer", "translate", "summarise", "summarize", "debug", "review", "look"];
    words.iter().any(|w| SCREEN.contains(w))
        || PHRASES.iter().any(|p| t.contains(p))
        || words.iter().enumerate().any(|(i, w)| POINTERS.contains(w) && !words.get(i + 1).map(|n| TIMES.contains(n)).unwrap_or(false))
        || words.windows(2).any(|w| DETS.contains(&w[0]) && THINGS.contains(&w[1]))
        || (VERBS.contains(&words.first().copied().unwrap_or("")) && (words.len() == 1 || (words.len() == 2 && (words[1] == "it" || THINGS.contains(&words[1])))))
}

#[cfg(test)]
mod tests {
    use super::wants_screen;

    #[test]
    fn plain_questions_send_no_screenshot() {
        for t in ["hi", "whats 1+1", "Island test 1: reply with OK", "explain gravity to me", "translate hello to french",
                  "what's happening this week", "answer in one word: capital of France", "see you later", "draw a chart of rainfall", "what is wrong with communism"] {
            assert!(!wants_screen(t), "{t}");
        }
    }

    #[test]
    fn screen_questions_send_one() {
        for t in ["", "where is this", "what's on my screen", "what app is on my screen? one line", "explain", "fix it", "what's the error",
                  "explain this", "what do these mean", "summarize the page", "what am i looking at"] {
            assert!(wants_screen(t), "{t}");
        }
    }
}

// ---------------------------------------------------------------------------
// System glue: synthetic keys, permissions, clipboard, screenshot
// ---------------------------------------------------------------------------

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}


/// True if we may send keystrokes. With `prompt`, macOS shows its "allow Accessibility" dialog.

pub fn screen_recording(prompt: bool) -> bool {
    unsafe {
        if CGPreflightScreenCaptureAccess() { return true; }
        if prompt { CGRequestScreenCaptureAccess(); }
        false
    }
}






// ---------------------------------------------------------------------------
// Screenshot via ScreenCaptureKit — in-process, so macOS's permission prompt stays
// up until answered, and our own island windows are left out of the picture.
// ---------------------------------------------------------------------------

/// Starts a capture of the main display; the receiver gets `true` once `path` holds a PNG.
pub fn capture_async(path: String, waker: crate::pacer::Waker) -> std::sync::mpsc::Receiver<bool> {
    use block2::RcBlock;
    use objc2_screen_capture_kit::*;
    let (tx, rx) = std::sync::mpsc::channel::<bool>();
    let my_pid = std::process::id() as i32;
    let main_id = unsafe { objc2_core_graphics::CGMainDisplayID() };
    let handler = RcBlock::new(move |content: *mut SCShareableContent, _err: *mut NSError| {
        let tx = tx.clone();
        let waker = waker.clone();
        let Some(content) = (unsafe { content.as_ref() }) else { let _ = tx.send(false); waker.wake(); return };
        unsafe {
            let displays = content.displays();
            let display = displays.iter().find(|d| d.displayID() == main_id).or_else(|| displays.iter().next());
            let Some(display) = display else { let _ = tx.send(false); waker.wake(); return };
            // leave Dynamic Island's own windows out of the shot
            let ours: Vec<Retained<SCWindow>> = content.windows().iter()
                .filter(|w| w.owningApplication().map(|a| a.processID() == my_pid).unwrap_or(false))
                .collect();
            let refs: Vec<&SCWindow> = ours.iter().map(|w| &**w).collect();
            let exclude = NSArray::from_slice(&refs);
            let filter = SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &display, &exclude);
            let config = SCStreamConfiguration::new();
            // ~2x the point size, capped so uploads stay quick
            let (w, h) = (display.width() as f64 * 2.0, display.height() as f64 * 2.0);
            let k = (2200.0 / w.max(h)).min(1.0);
            config.setWidth((w * k) as usize);
            config.setHeight((h * k) as usize);
            config.setShowsCursor(false);
            let path = path.clone();
            let done = RcBlock::new(move |img: *mut objc2_core_graphics::CGImage, _e: *mut NSError| {
                let ok = (|| {
                    let img = img.as_ref()?;
                    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), img);
                    let data = rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())?;
                    Some(data.writeToFile_atomically(&NSString::from_str(&path), true))
                })().unwrap_or(false);
                let _ = tx.send(ok);
                waker.wake();
            });
            SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(&filter, &config, Some(&done));
        }
    });
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler); }
    rx
}

// ---------------------------------------------------------------------------
// Sending to the Claude app: deep link + paste the screenshot + press Enter
// ---------------------------------------------------------------------------

use std::ffi::c_void;
use std::time::{Duration, Instant};

const OWN_BUNDLE: &str = "com.clayton.dynamicisland";

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGEventCreateKeyboardEvent(source: *const c_void, keycode: u16, down: bool) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" { fn CFRelease(p: *const c_void); }

const KEY_V: u16 = 9;
const KEY_N: u16 = 45;
const KEY_RETURN: u16 = 36;
const KEY_R: u16 = 15;
const FLAG_CMD: u64 = 0x0010_0000;

fn press(key: u16, cmd: bool) {
    unsafe {
        for down in [true, false] {
            let e = CGEventCreateKeyboardEvent(std::ptr::null(), key, down);
            if e.is_null() { return; }
            CGEventSetFlags(e, if cmd { FLAG_CMD } else { 0 });
            CGEventPost(0, e);
            CFRelease(e);
        }
    }
}

/// True if we may send keystrokes. With `prompt`, macOS shows its "allow Accessibility" dialog.
pub fn accessibility(prompt: bool) -> bool {
    unsafe {
        if AXIsProcessTrusted() { return true; }
        if prompt {
            let key = NSString::from_str("AXTrustedCheckOptionPrompt");
            let val = NSNumber::new_bool(true);
            let dict = NSDictionary::from_slices(&[&*key], &[&*val]);
            AXIsProcessTrustedWithOptions(Retained::as_ptr(&dict) as *const c_void);
        }
        false
    }
}

const SABINE: &str = "com.claytonhax.sabine";

/// Is Sabine's app process up? It runs as Python (`python -m app.macos`), so look for that.
fn sabine_running() -> bool {
    Command::new("/usr/bin/pgrep").args(["-f", "[Pp]ython.* -m app[.]macos"]).stdout(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

/// One small JSON request to Sabine's local server (127.0.0.1, ports 8000-8019). Localhost, short timeouts.
fn sabine_post(path: &str, body: &str) -> Option<serde_json::Value> {
    use std::io::{BufRead, BufReader, Read, Write};
    for port in 8000u16..8020 {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let Ok(mut s) = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(60)) else { continue };
        s.set_read_timeout(Some(Duration::from_millis(800))).ok();
        let req = format!("POST {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        if s.write_all(req.as_bytes()).is_err() { continue; }
        // the server answers HTTP/1.1 and may keep the socket open: read exactly Content-Length
        let mut r = BufReader::new(s);
        let mut len = 0usize;
        loop {
            let mut l = String::new();
            if r.read_line(&mut l).unwrap_or(0) == 0 { break; }
            if l == "\r\n" { break; }
            if let Some(v) = l.to_ascii_lowercase().strip_prefix("content-length:") { len = v.trim().parse().unwrap_or(0); }
        }
        if len == 0 || len > 4 << 20 { continue; }
        let mut buf = vec![0u8; len];
        if r.read_exact(&mut buf).is_err() { continue; }
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&buf) { if v.get("state").is_some() { return Some(v); } }
    }
    None
}

/// Puts Sabine in its Chat workspace. True if it had to switch (it was in Code).
fn sabine_to_chat() -> bool {
    let Some(v) = sabine_post("/api/state", r#"{"patch":{}}"#) else { return false };
    if v["state"]["workspace"].as_str() != Some("code") { return false; }
    sabine_post("/api/state", r#"{"patch":{"workspace":"chat"}}"#)
        .map(|v| v["state"]["workspace"].as_str() == Some("chat")).unwrap_or(false)
}

fn frontmost_bundle() -> String {
    unsafe {
        NSWorkspace::sharedWorkspace().frontmostApplication()
            .and_then(|a| a.bundleIdentifier()).map(|s| s.to_string()).unwrap_or_default()
    }
}

fn clipboard_text() -> Option<String> {
    unsafe { NSPasteboard::generalPasteboard().stringForType(NSPasteboardTypeString).map(|s| s.to_string()) }
}

fn set_clipboard_text(s: &str) {
    unsafe {
        let pb = NSPasteboard::generalPasteboard();
        pb.clearContents();
        pb.setString_forType(&NSString::from_str(s), NSPasteboardTypeString);
    }
}

fn set_clipboard_png(path: &str) -> bool {
    unsafe {
        let Some(data) = NSData::dataWithContentsOfFile(&NSString::from_str(path)) else { return false };
        let pb = NSPasteboard::generalPasteboard();
        pb.clearContents();
        pb.setData_forType(Some(&data), NSPasteboardTypePNG)
    }
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

use std::collections::VecDeque;
use crate::apps::{self, AppId};

/// One scripted action after the target app is in front. Each carries the pause that follows it.
#[derive(Clone, Copy, PartialEq)]
enum Act { NewChat, PasteText, PasteShot, Return, Restore, SabineChat, Reload }

/// What to wait for after opening.
enum Wait { Bundle(&'static str), Browser { was: String }, Until(Instant) }

/// Per-target plan, decided once when the job starts.
struct Plan {
    /// Command-line args for `open` (a URL, or `-b <bundle>`).
    open: Vec<String>,
    wait: Option<Wait>,
    /// Settle time once the app is in front.
    settle: u64,
    /// Actions to run (text/new-chat acts only when the route needs them).
    acts: Vec<(Act, u64)>,
    /// Without Accessibility: what to put on the clipboard and tell the user.
    manual_hint: &'static str,
}

fn is_native(t: AppId) -> bool { apps::installed_path(t).is_some() }

fn web_base(t: AppId) -> &'static str {
    match t { AppId::ChatGpt => "https://chatgpt.com/", AppId::Perplexity => "https://www.perplexity.ai/", AppId::Sabine => "https://getsabine.com", _ => "https://claude.ai/new" }
}

/// URL that opens a web chat with the text pre-filled.
fn web_url(t: AppId, text: &str) -> String {
    if text.is_empty() { return web_base(t).to_string(); }
    let q = url_encode(text);
    match t {
        AppId::ChatGpt => format!("https://chatgpt.com/?q={q}"),
        AppId::Perplexity => format!("https://www.perplexity.ai/search?q={q}"),
        AppId::Sabine => web_base(t).to_string(),
        _ => format!("https://claude.ai/new?q={q}"),
    }
}

fn plan(t: AppId, text: &str, has_shot: bool, auto_send: bool) -> Plan {
    let native = is_native(t);
    let has_text = !text.is_empty();
    let ret = |v: &mut Vec<(Act, u64)>| { if auto_send { v.push((Act::Return, 1500)); } };
    let mut acts: Vec<(Act, u64)> = Vec::new();
    let bundle = t.bundles().first().copied().unwrap_or("");
    match (t, native) {
        // Claude app: the deep link carries the text, we only paste the screenshot.
        (AppId::Claude, true) => {
            if has_shot { acts.push((Act::PasteShot, 1500)); }
            ret(&mut acts); acts.push((Act::Restore, 0));
            let url = if has_text { format!("claude://claude.ai/new?q={}", url_encode(text)) } else { "claude://claude.ai/new".into() };
            Plan { open: vec![url], wait: Some(Wait::Bundle(bundle)), settle: 850, acts,
                   manual_hint: "Press ⌘V in Claude to paste the screenshot" }
        }
        // Sabine: like ChatGPT (⌘N, paste, Return), but a cold start loads its web UI first, so wait longer.
        (AppId::Sabine, true) => {
            let running = sabine_running();
            acts.push((Act::SabineChat, 40));
            acts.push((Act::NewChat, 450));
            if has_text { acts.push((Act::PasteText, 400)); }
            if has_shot { acts.push((Act::PasteShot, 1500)); }
            ret(&mut acts); acts.push((Act::Restore, 0));
            Plan { open: vec!["-b".into(), bundle.into()], wait: Some(Wait::Bundle(bundle)), settle: if running { 600 } else { 5000 }, acts,
                   manual_hint: "Press ⌘V in Sabine to paste" }
        }
        // Native ChatGPT / Perplexity: activate, new chat, paste text, paste screenshot.
        (_, true) => {
            acts.push((Act::NewChat, 450));
            if has_text { acts.push((Act::PasteText, 400)); }
            if has_shot { acts.push((Act::PasteShot, 1500)); }
            ret(&mut acts); acts.push((Act::Restore, 0));
            Plan { open: vec!["-b".into(), bundle.into()], wait: Some(Wait::Bundle(bundle)), settle: 500, acts,
                   manual_hint: "Press ⌘V to paste" }
        }
        // Siri: summon it, then type into Type to Siri's box and press Return (Siri always needs the Return).
        // Siri's panel isn't a normal frontmost app, so wait a fixed beat instead of watching for it.
        (AppId::Siri, _) => {
            if has_text { acts.push((Act::PasteText, 250)); }
            acts.push((Act::Return, 1200));
            acts.push((Act::Restore, 0));
            Plan { open: vec!["-b".into(), bundle.into()], wait: Some(Wait::Until(Instant::now() + Duration::from_millis(900))), settle: 0, acts,
                   manual_hint: "Your question is copied. Press ⌘V in Siri's box" }
        }
        // ChatGPT web + screenshot: image first, then the text, then Return.
        (AppId::ChatGpt, false) if has_shot => {
            acts.push((Act::PasteShot, 1500));
            if has_text { acts.push((Act::PasteText, 400)); }
            ret(&mut acts); acts.push((Act::Restore, 0));
            Plan { open: vec![web_base(t).into()], wait: Some(Wait::Browser { was: frontmost_bundle() }), settle: 2500, acts,
                   manual_hint: "Press ⌘V in the browser to paste" }
        }
        // Everything else on the web: the URL carries the text. A screenshot can only ride the clipboard.
        _ => Plan { open: vec![web_url(t, text)], wait: None, settle: 0, acts: vec![],
                    manual_hint: "Screenshot copied. Press ⌘V in the page to paste it" },
    }
}

enum Step { Open, WaitFront(Instant), Run, Done }

/// Advanced every frame, never blocks the UI.
pub struct SendJob {
    target: AppId,
    text: String,
    shot: Option<String>,
    auto_send: bool,
    step: Step,
    at: Instant,
    plan: Option<Plan>,
    queue: VecDeque<(Act, u64)>,
    saved_clip: Option<String>,
    clip_saved: bool,
    ax: bool,
    /// Since when the target hasn't been in front (while keys are due).
    lost: Option<Instant>,
    pub notice: Option<String>,
}

fn name(t: AppId) -> &'static str { t.title() }

impl SendJob {
    pub fn new(target: AppId, text: String, shot: Option<String>, auto_send: bool) -> SendJob {
        SendJob { target, text: text.trim().to_string(), shot, auto_send, step: Step::Open, at: Instant::now(),
                  plan: None, queue: VecDeque::new(), saved_clip: None, clip_saved: false,
                  ax: accessibility(false), lost: None, notice: None }
    }

    pub fn done(&self) -> bool { matches!(self.step, Step::Done) }
    /// When `advance()` next has work to do (None once done). Lets the pacer sleep between steps.
    pub fn next_at(&self) -> Option<Instant> { (!self.done()).then_some(self.at) }

    /// Is the app we're scripting still the one receiving keys?
    fn target_in_front(&self) -> bool {
        let front = frontmost_bundle();
        match self.plan.as_ref().and_then(|p| p.wait.as_ref()) {
            Some(Wait::Bundle(b)) => front == *b || (*b == SABINE && front == "org.python.python"),
            _ => front != OWN_BUNDLE, // Siri's panel and browsers: just never type into the island itself
        }
    }

    fn save_clip(&mut self) {
        if !self.clip_saved { self.saved_clip = clipboard_text(); self.clip_saved = true; }
    }

    fn finish(&mut self) {
        if let Some(s) = self.saved_clip.take() { set_clipboard_text(&s); }
        if let Some(p) = &self.shot { let _ = std::fs::remove_file(p); }
        self.step = Step::Done;
    }

    pub fn advance(&mut self) {
        let now = Instant::now();
        if now < self.at { return; }
        match self.step {
            Step::Open => {
                let has_shot = self.shot.is_some();
                let p = plan(self.target, &self.text, has_shot, self.auto_send);
                // `open` waits on LaunchServices (0.3-2 s for a cold app): never block the UI thread on it.
                // WaitFront below polls for the app coming forward anyway.
                let args = p.open.clone();
                std::thread::spawn(move || { let _ = Command::new("/usr/bin/open").args(&args).status(); });
                if p.wait.is_none() {
                    // web route where the URL carries the text; a screenshot can only ride the clipboard
                    if let Some(path) = self.shot.clone() {
                        set_clipboard_png(&path);
                        self.notice = Some(format!("{}.", p.manual_hint));
                        // keep the file around briefly is unnecessary: the clipboard holds the image
                        let _ = std::fs::remove_file(&path);
                    }
                    self.step = Step::Done;
                    return;
                }
                self.step = Step::WaitFront(now + Duration::from_secs(8));
                self.at = now + Duration::from_millis(80);
                self.plan = Some(p);
            }
            Step::WaitFront(deadline) => {
                let front = frontmost_bundle();
                let ready = match &self.plan.as_ref().unwrap().wait {
                    // Sabine's launcher execs Python, so its window belongs to org.python.python
                    Some(Wait::Bundle(b)) => front == *b || (*b == SABINE && front == "org.python.python" && sabine_running()),
                    Some(Wait::Browser { was }) => front != OWN_BUNDLE && !front.is_empty() && (front != *was || now + Duration::from_secs(6) > deadline),
                    Some(Wait::Until(t)) => now >= *t,
                    None => true,
                };
                if ready {
                    let p = self.plan.as_ref().unwrap();
                    self.at = now + Duration::from_millis(p.settle);
                    let acts = p.acts.clone();
                    if !self.ax && !acts.is_empty() && acts.iter().any(|a| a.0 != Act::Restore) {
                        // no Accessibility: leave things on the clipboard and say what to press
                        let hint = if self.shot.is_none() && self.text.is_empty() || (self.shot.is_none() && self.target == AppId::Claude) {
                            "Press Enter to send".to_string()
                        } else { p.manual_hint.to_string() };
                        accessibility(true);
                        if let Some(path) = self.shot.clone() { set_clipboard_png(&path); }
                        else if !self.text.is_empty() && self.target != AppId::Claude { set_clipboard_text(&self.text); }
                        self.notice = Some(format!("{hint}. Allow Accessibility for Dynamic Island to automate this."));
                        self.step = Step::Done;
                        return;
                    }
                    self.queue = acts.into();
                    self.step = Step::Run;
                } else if now > deadline {
                    self.notice = Some(format!("Couldn't open {}.", name(self.target)));
                    self.step = Step::Done;
                } else { self.at = now + Duration::from_millis(80); }
            }
            Step::Run => {
                // Keys go to whatever has focus, so only press them with the target in front.
                if self.queue.front().map(|a| a.0 != Act::Restore).unwrap_or(false) && !self.target_in_front() {
                    let since = *self.lost.get_or_insert(now);
                    if now.duration_since(since) > Duration::from_secs(5) {
                        self.notice = Some(format!("{} lost focus, so your message wasn't sent. Press Enter there to send it.", name(self.target)));
                        self.finish();
                    } else { self.at = now + Duration::from_millis(80); }
                    return;
                }
                if self.lost.take().is_some() { self.at = now + Duration::from_millis(250); return; } // just back: let its text box take focus
                let Some((act, pause)) = self.queue.pop_front() else { self.finish(); return };
                match act {
                    Act::NewChat => press(KEY_N, true),
                    Act::PasteText => { self.save_clip(); set_clipboard_text(&self.text.clone()); press(KEY_V, true); }
                    Act::PasteShot => {
                        if let Some(path) = self.shot.clone() { self.save_clip(); if set_clipboard_png(&path) { press(KEY_V, true); } }
                    }
                    Act::Return => press(KEY_RETURN, false),
                    Act::Restore => { self.finish(); return; }
                    Act::Reload => press(KEY_R, true),
                    Act::SabineChat => {
                        // questions from the island go to Chat, not Code: switch Sabine over (and reload its
                        // page so the window shows it) only when it's in Code
                        // reloading while a Code chat is open would reopen it (and flip back to Code), so start a
                        // new chat first (the page goes to "/"), then reload so the window shows Chat
                        if sabine_to_chat() {
                            press(KEY_N, true);
                            self.queue.push_front((Act::Reload, 2500));
                            self.at = now + Duration::from_millis(400);
                            return;
                        }
                    }
                }
                self.at = now + Duration::from_millis(pause.max(40));
                if self.queue.is_empty() { self.queue.push_back((Act::Restore, 0)); }
            }
            Step::Done => {}
        }
    }
}

/// Short phrase for the ask bar's hint line.
pub fn send_target_hint(target: AppId) -> &'static str {
    if !target.is_ai() { return ""; }
    let native = is_native_cached(target);
    match (target, native) {
        (AppId::Claude, true) => "⏎ opens a new Claude chat",
        (AppId::Claude, false) => "⏎ asks Claude on the web",
        (AppId::ChatGpt, true) => "⏎ opens a new ChatGPT chat",
        (AppId::ChatGpt, false) => "⏎ asks ChatGPT on the web",
        (AppId::Siri, _) => "⏎ types to Siri (turn on Type to Siri)",
        (AppId::Sabine, true) => "⏎ opens a new Sabine chat",
        (AppId::Sabine, false) => "Sabine isn't installed — getsabine.com",
        (_, true) => "⏎ searches in Perplexity",
        _ => "⏎ searches Perplexity on the web",
    }
}

/// Launch Services lookups are cheap but the hint may be asked for every frame; refresh every 20 s.
fn is_native_cached(t: AppId) -> bool {
    thread_local! { static C: std::cell::RefCell<Option<(Instant, [bool; 3])>> = const { std::cell::RefCell::new(None) }; }
    if t == AppId::Siri { return true; }
    if t == AppId::Sabine { return apps::installed_path(AppId::Sabine).is_some(); }
    let idx = match t { AppId::Claude => 0, AppId::ChatGpt => 1, _ => 2 };
    C.with(|c| {
        let mut c = c.borrow_mut();
        if c.as_ref().map(|(at, _)| at.elapsed() > Duration::from_secs(20)).unwrap_or(true) {
            *c = Some((Instant::now(), [is_native(AppId::Claude), is_native(AppId::ChatGpt), is_native(AppId::Perplexity)]));
        }
        c.as_ref().unwrap().1[idx]
    })
}

