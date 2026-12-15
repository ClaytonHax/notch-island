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
    let t = text.to_lowercase();
    if t.trim().is_empty() { return true; } // empty message = "look at this"
    let words: Vec<&str> = t.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|w| !w.is_empty()).collect();
    const WORDS: [&str; 34] = [
        "this", "these", "here", "screen", "see", "look", "error", "errors", "explain", "fix", "solve", "answer",
        "page", "window", "tab", "chart", "graph", "diagram", "image", "picture", "photo", "screenshot",
        "translate", "summarise", "summarize", "summary", "highlighted", "selected", "above", "below",
        "debug", "bug", "wrong", "review",
    ];
    const PHRASES: [&str; 10] = [
        "what's on", "whats on", "what is on", "what am i", "help me with", "how do i do", "what does it",
        "is this", "check my", "on my screen",
    ];
    words.iter().any(|w| WORDS.contains(w)) || PHRASES.iter().any(|p| t.contains(p))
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
pub fn capture_async(path: String) -> std::sync::mpsc::Receiver<bool> {
    use block2::RcBlock;
    use objc2_screen_capture_kit::*;
    let (tx, rx) = std::sync::mpsc::channel::<bool>();
    let my_pid = std::process::id() as i32;
    let main_id = unsafe { objc2_core_graphics::CGMainDisplayID() };
    let handler = RcBlock::new(move |content: *mut SCShareableContent, _err: *mut NSError| {
        let tx = tx.clone();
        let Some(content) = (unsafe { content.as_ref() }) else { let _ = tx.send(false); return };
        unsafe {
            let displays = content.displays();
            let display = displays.iter().find(|d| d.displayID() == main_id).or_else(|| displays.iter().next());
            let Some(display) = display else { let _ = tx.send(false); return };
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

const CLAUDE_BUNDLE: &str = "com.anthropic.claudefordesktop";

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
const KEY_RETURN: u16 = 36;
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

enum Step { Open, WaitFront(Instant), Paste, Send, Restore, Done }

/// Advanced every frame — never blocks the UI.
pub struct SendJob {
    text: String,
    shot: Option<String>,
    auto_send: bool,
    step: Step,
    at: Instant,
    saved_clip: Option<String>,
    ax: bool,
    pub notice: Option<String>,
}

impl SendJob {
    pub fn new(text: String, shot: Option<String>, auto_send: bool) -> SendJob {
        SendJob { text, shot, auto_send, step: Step::Open, at: Instant::now(), saved_clip: None,
                  ax: accessibility(false), notice: None }
    }

    pub fn done(&self) -> bool { matches!(self.step, Step::Done) }

    pub fn advance(&mut self) {
        let now = Instant::now();
        if now < self.at { return; }
        match self.step {
            Step::Open => {
                let t = self.text.trim();
                let url = if t.is_empty() { "claude://claude.ai/new".to_string() } else { format!("claude://claude.ai/new?q={}", url_encode(t)) };
                let _ = Command::new("open").arg(&url).status();
                self.step = Step::WaitFront(now + Duration::from_secs(8));
                self.at = now + Duration::from_millis(80);
            }
            Step::WaitFront(deadline) => {
                if frontmost_bundle() == CLAUDE_BUNDLE {
                    self.step = Step::Paste;
                    self.at = now + Duration::from_millis(850); // let the new chat's box take focus
                } else if now > deadline {
                    self.notice = Some("Couldn't open the Claude app.".into());
                    self.step = Step::Done;
                } else { self.at = now + Duration::from_millis(80); }
            }
            Step::Paste => {
                if let Some(path) = self.shot.clone() {
                    self.saved_clip = clipboard_text();
                    set_clipboard_png(&path);
                    if self.ax {
                        press(KEY_V, true);
                        self.step = Step::Send;
                        self.at = now + Duration::from_millis(1500); // image upload
                    } else {
                        accessibility(true);
                        self.notice = Some("Screenshot copied — press ⌘V in Claude. Allow Accessibility for Dynamic Island to automate this.".into());
                        self.step = Step::Done;
                    }
                } else {
                    self.step = Step::Send;
                    self.at = now + Duration::from_millis(120);
                }
            }
            Step::Send => {
                if self.auto_send {
                    if self.ax { press(KEY_RETURN, false); }
                    else { accessibility(true); self.notice = Some("Press Enter in Claude to send. Allow Accessibility for Dynamic Island to send automatically.".into()); }
                }
                self.step = Step::Restore;
                self.at = now + Duration::from_millis(1500);
            }
            Step::Restore => {
                if let Some(s) = self.saved_clip.take() { set_clipboard_text(&s); }
                if let Some(p) = &self.shot { let _ = std::fs::remove_file(p); }
                self.step = Step::Done;
            }
            Step::Done => {}
        }
    }
}
