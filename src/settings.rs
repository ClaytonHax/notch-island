//! Settings storage, the Settings window, Claude Code hooks, login item and uninstall.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{json, Value};
use std::path::PathBuf;

use crate::ActionTarget;

pub const TAG_QUIT: isize = 100;
pub const TAG_UNINSTALL: isize = 101;
const LABEL: &str = "com.clayton.dynamicisland";

fn home() -> PathBuf { PathBuf::from(std::env::var("HOME").unwrap_or_default()) }
fn support_dir() -> PathBuf { home().join("Library/Application Support/DynamicIsland") }
fn agent_path() -> PathBuf { home().join(format!("Library/LaunchAgents/{LABEL}.plist")) }
fn exe() -> String { std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default() }
fn ns(s: &str) -> Retained<NSString> { NSString::from_str(s) }

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Settings {
    pub expanded_scale: f64,
    pub model: String,
    pub smart_screen: bool,
    pub haptics: bool,
    pub login: bool,
    pub last_five: f64,
    pub last_week: f64,
    pub auto_send: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { expanded_scale: 1.0, model: "sonnet".into(), smart_screen: true, haptics: true, login: false,
                   last_five: -1.0, last_week: -1.0, auto_send: true }
    }
}

impl Settings {
    pub fn load() -> Settings {
        let mut s = Settings::default();
        if let Ok(txt) = std::fs::read_to_string(support_dir().join("settings.json")) {
            if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                let f = |k: &str, d: f64| v[k].as_f64().unwrap_or(d);
                let b = |k: &str, d: bool| v[k].as_bool().unwrap_or(d);
                s.expanded_scale = f("expanded_scale", s.expanded_scale).clamp(0.7, 1.3);
                if let Some(m) = v["model"].as_str() { if ["haiku", "sonnet", "opus"].contains(&m) { s.model = m.into(); } }
                s.smart_screen = b("smart_screen", s.smart_screen);
                s.haptics = b("haptics", s.haptics);
                s.login = b("login", s.login);
                s.last_five = f("last_five", -1.0);
                s.last_week = f("last_week", -1.0);
                s.auto_send = b("auto_send", true);
            }
        }
        s
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(support_dir());
        let v = json!({
            "expanded_scale": self.expanded_scale, "model": self.model, "smart_screen": self.smart_screen,
            "haptics": self.haptics, "login": self.login, "last_five": self.last_five, "last_week": self.last_week, "auto_send": self.auto_send,
        });
        let _ = std::fs::write(support_dir().join("settings.json"), serde_json::to_string_pretty(&v).unwrap());
    }
}

// ---------------------------------------------------------------------------
// Settings window
// ---------------------------------------------------------------------------

pub struct SettingsWindow {
    window: Retained<NSWindow>,
    size: Retained<NSSlider>,
    size_val: Retained<NSTextField>,
    model: Retained<NSPopUpButton>,
    checks: Vec<(&'static str, Retained<NSButton>)>,
}

fn r(x: f64, y: f64, w: f64, h: f64) -> NSRect { NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)) }
const MODELS: [(&str, &str); 3] = [("haiku", "Haiku — fastest"), ("sonnet", "Sonnet — balanced"), ("opus", "Opus — smartest")];

impl SettingsWindow {
    pub fn new(mtm: MainThreadMarker, target: &ActionTarget, s: &Settings) -> SettingsWindow {
        const W: f64 = 440.0;
        const H: f64 = 380.0;
        let t: &AnyObject = target;
        let act = Some(sel!(clicked:));
        unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm), r(0.0, 0.0, W, H),
                NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable,
                NSBackingStoreType::Buffered, false);
            window.setTitle(&ns("Dynamic Island"));
            window.setReleasedWhenClosed(false);
            window.center();
            let cv = window.contentView().unwrap();
            let top = |y: f64, h: f64| H - y - h;
            let label = |text: &str, size: f64, bold: bool, grey: bool, x: f64, y: f64, w: f64| {
                let l = NSTextField::labelWithString(&ns(text), mtm);
                let font = if bold { NSFont::boldSystemFontOfSize(size) } else { NSFont::systemFontOfSize(size) };
                l.setFont(Some(&font));
                if grey { l.setTextColor(Some(&NSColor::secondaryLabelColor())); }
                l.setFrame(r(x, top(y, size + 6.0), w, size + 6.0));
                cv.addSubview(&l);
                l
            };
            let check = |title: &str, on: bool, y: f64| {
                let b = NSButton::checkboxWithTitle_target_action(&ns(title), Some(t), act, mtm);
                b.setState(if on { 1 } else { 0 });
                b.setTag(10);
                b.setFrame(r(24.0, top(y, 20.0), W - 48.0, 20.0));
                cv.addSubview(&b);
                b
            };

            label("Dynamic Island", 22.0, true, false, 24.0, 18.0, 400.0);
            label("Hover or click the notch to ask Claude. Open the app again for these settings.", 12.0, false, true, 24.0, 50.0, 400.0);
            let model = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), r(0.0, 0.0, 1.0, 1.0), false);

            label("Panel size", 13.0, true, false, 24.0, 146.0, 200.0);
            let size = NSSlider::sliderWithValue_minValue_maxValue_target_action(s.expanded_scale, 0.7, 1.3, Some(t), act, mtm);
            size.setFrame(r(24.0, top(168.0, 24.0), W - 110.0, 24.0)); size.setTag(1); size.setContinuous(true);
            cv.addSubview(&size);
            let size_val = label("", 12.0, false, true, W - 76.0, 170.0, 56.0);

            let mut checks: Vec<(&'static str, Retained<NSButton>)> = Vec::new();
            checks.push(("auto_send", check("Send automatically (otherwise just fill in the message)", s.auto_send, 96.0)));
            checks.push(("smart_screen", check("Only attach my screen when the question needs it", s.smart_screen, 208.0)));
            checks.push(("haptics", check("Trackpad tap when an answer finishes", s.haptics, 232.0)));
            checks.push(("login", check("Start Dynamic Island when I log in", s.login, 256.0)));
            label("Screenshots need Screen Recording; pasting & sending need Accessibility.", 11.0, false, true, 24.0, 290.0, W - 48.0);
            label("macOS asks for both the first time.", 11.0, false, true, 24.0, 306.0, W - 48.0);

            let button = |title: &str, tag: isize, x: f64, w: f64| {
                let b = NSButton::buttonWithTitle_target_action(&ns(title), Some(t), act, mtm);
                b.setTag(tag);
                b.setFrame(r(x, 20.0, w, 30.0));
                cv.addSubview(&b);
                b
            };
            button("Quit", TAG_QUIT, W - 230.0, 90.0);
            let un = button("Uninstall…", TAG_UNINSTALL, W - 134.0, 114.0);
            un.setBezelColor(Some(&NSColor::systemRedColor()));

            let w = SettingsWindow { window, size, size_val, model, checks };
            w.update_labels(s);
            w
        }
    }

    pub fn show(&self, mtm: MainThreadMarker) {
        unsafe {
            let app = NSApplication::sharedApplication(mtm);
            app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
            self.window.makeKeyAndOrderFront(None);
            app.activateIgnoringOtherApps(true);
        }
    }

    pub fn is_visible(&self) -> bool { unsafe { self.window.isVisible() } }

    pub fn read(&self, old: &Settings) -> Settings {
        unsafe {
            let mut s = old.clone();
            s.expanded_scale = (self.size.doubleValue() * 100.0).round() / 100.0;
            let i = self.model.indexOfSelectedItem().max(0) as usize;
            s.model = MODELS.get(i).map(|m| m.0).unwrap_or("sonnet").to_string();
            for (k, b) in &self.checks {
                let on = b.state() == 1;
                match *k { "auto_send" => s.auto_send = on, "smart_screen" => s.smart_screen = on, "haptics" => s.haptics = on, "login" => s.login = on, _ => {} }
            }
            s
        }
    }

    pub fn update_labels(&self, s: &Settings) {
        unsafe { self.size_val.setStringValue(&ns(&format!("{:.0}%", s.expanded_scale * 100.0))); }
    }
}

// ---------------------------------------------------------------------------
// Claude Code hooks (~/.claude/settings.json). Only touches entries it added.
// ---------------------------------------------------------------------------

const EVENTS: [&str; 6] = ["UserPromptSubmit", "PreToolUse", "PostToolUse", "Notification", "Stop", "SessionEnd"];

fn claude_settings_path() -> PathBuf { home().join(".claude/settings.json") }

fn is_ours(entry: &Value) -> bool {
    entry["hooks"].as_array().map(|hs| hs.iter().any(|h| {
        h["command"].as_str().map(|c| c.contains("notch-island") && c.trim_end().ends_with(" hook")).unwrap_or(false)
    })).unwrap_or(false)
}

fn strip_ours(v: &mut Value) {
    if let Some(hooks) = v.get_mut("hooks").and_then(|h| h.as_object_mut()) {
        for ev in EVENTS {
            if let Some(arr) = hooks.get_mut(ev).and_then(|a| a.as_array_mut()) {
                arr.retain(|e| !is_ours(e));
            }
            if hooks.get(ev).and_then(|a| a.as_array()).map(|a| a.is_empty()).unwrap_or(false) { hooks.remove(ev); }
        }
        if hooks.is_empty() { v.as_object_mut().unwrap().remove("hooks"); }
    }
}

fn read_claude_settings() -> Result<Value, String> {
    let p = claude_settings_path();
    match std::fs::read_to_string(&p) {
        Ok(t) if !t.trim().is_empty() => serde_json::from_str(&t).map_err(|e| format!("couldn't parse {}: {e}", p.display())),
        _ => Ok(json!({})),
    }
}

fn write_claude_settings(v: &Value) -> Result<(), String> {
    let p = claude_settings_path();
    let backup = home().join(".claude/settings.json.before-dynamic-island");
    if p.exists() && !backup.exists() { let _ = std::fs::copy(&p, &backup); }
    let _ = std::fs::create_dir_all(home().join(".claude"));
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(v).unwrap() + "\n").map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

pub fn install_claude_hooks() -> Result<(), String> {
    let mut v = read_claude_settings()?;
    strip_ours(&mut v);
    let cmd = format!("\"{}\" hook", exe());
    let obj = v.as_object_mut().ok_or("settings.json isn't an object")?;
    let hooks = obj.entry("hooks").or_insert(json!({})).as_object_mut().ok_or("hooks isn't an object")?;
    for ev in EVENTS {
        let arr = hooks.entry(ev).or_insert(json!([])).as_array_mut().ok_or("bad hooks array")?;
        let mut entry = json!({ "hooks": [ { "type": "command", "command": cmd, "timeout": 5 } ] });
        if ev == "PreToolUse" || ev == "PostToolUse" { entry["matcher"] = json!("*"); }
        arr.push(entry);
    }
    write_claude_settings(&v)
}

pub fn remove_claude_hooks() -> Result<(), String> {
    let mut v = read_claude_settings()?;
    strip_ours(&mut v);
    write_claude_settings(&v)
}

// ---------------------------------------------------------------------------
// Login item (LaunchAgent)
// ---------------------------------------------------------------------------

pub fn set_login_item(on: bool) {
    let p = agent_path();
    if on {
        let plist = format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key><array><string>{}</string><string>--background</string></array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
</dict>
</plist>
"#, exe());
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(&p, plist);
    } else {
        let uid = std::process::Command::new("id").arg("-u").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        let _ = std::process::Command::new("launchctl").args(["bootout", &format!("gui/{uid}/{LABEL}")]).output();
        let _ = std::fs::remove_file(&p);
    }
}

// ---------------------------------------------------------------------------
// Uninstall
// ---------------------------------------------------------------------------

pub fn confirm_uninstall(mtm: MainThreadMarker) -> bool {
    unsafe {
        let a = NSAlert::new(mtm);
        a.setMessageText(&ns("Uninstall Dynamic Island?"));
        a.setInformativeText(&ns("This removes the app, its settings, its chat history folder and the login item. Claude Code and the Claude app are left alone."));
        a.setAlertStyle(NSAlertStyle::Warning);
        a.addButtonWithTitle(&ns("Uninstall"));
        a.addButtonWithTitle(&ns("Cancel"));
        a.runModal() == 1000
    }
}

pub fn cleanup_socket() { let _ = std::fs::remove_file(crate::SOCK); }

pub fn uninstall() {
    let _ = remove_claude_hooks();
    set_login_item(false);
    let _ = std::fs::remove_dir_all(support_dir());
    cleanup_socket();
    // remove the app bundle we're running from (only if it really is ours)
    if let Ok(p) = std::env::current_exe() {
        if let Some(app) = p.ancestors().find(|a| a.extension().map(|e| e == "app").unwrap_or(false)) {
            if app.file_name().map(|n| n == "Dynamic Island.app").unwrap_or(false) {
                let _ = std::fs::remove_dir_all(app);
            }
        }
    }
}
