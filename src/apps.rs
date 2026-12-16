//! The apps that can live in the island, in one place: ids, names, icons, availability.

use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_foundation::*;
use std::collections::HashMap;
use std::sync::Mutex;

/// What typing in a custom app's panel does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Action {
    /// URL with `{q}` for the percent-encoded text.
    pub template: &'static str,
    pub placeholder: &'static str,
}

/// An app added from the library. Everything is `'static` (leaked once on intern) so `AppId` stays `Copy`.
#[derive(Clone, Copy, Debug)]
pub struct CustomApp {
    pub key: &'static str,
    pub name: &'static str,
    pub bundles: &'static [&'static str],
    pub url: Option<&'static str>,
    pub action: Option<Action>,
    pub accent: (f64, f64, f64),
}

static REG: Mutex<Vec<CustomApp>> = Mutex::new(Vec::new());

fn leak(s: &str) -> &'static str { Box::leak(s.to_string().into_boxed_str()) }

/// Registers (or finds) a custom app by key. Same key, same `AppId`, for the whole process.
pub fn intern(key: &str, name: &str, bundle: Option<&str>, url: Option<&'static str>, action: Option<Action>, accent: (f64, f64, f64)) -> AppId {
    let mut reg = REG.lock().unwrap();
    if let Some(i) = reg.iter().position(|c| c.key == key) { return AppId::Custom(i as u16); }
    if reg.len() >= u16::MAX as usize { return AppId::Claude; }
    let bundles: &'static [&'static str] = match bundle { Some(b) => Box::leak(vec![leak(b)].into_boxed_slice()), None => &[] };
    reg.push(CustomApp { key: leak(key), name: leak(name), bundles, url, action, accent });
    AppId::Custom((reg.len() - 1) as u16)
}

/// A pleasant colour derived from a name (for apps without a catalog colour).
pub fn accent_from_name(name: &str) -> (f64, f64, f64) {
    let mut h: u32 = 2166136261;
    for b in name.bytes() { h = (h ^ b as u32).wrapping_mul(16777619); }
    let hue = (h % 360) as f64 / 60.0;
    let (s, v) = (0.55, 0.92);
    let c = v * s;
    let x = c * (1.0 - (hue % 2.0 - 1.0).abs());
    let (r, g, b) = match hue as u32 { 0 => (c, x, 0.0), 1 => (x, c, 0.0), 2 => (0.0, c, x), 3 => (0.0, x, c), 4 => (x, 0.0, c), _ => (c, 0.0, x) };
    let m = v - c;
    (r + m, g + m, b + m)
}

pub fn accent_from_hex(hex: u32, name: &str) -> (f64, f64, f64) {
    if hex == 0 { return accent_from_name(name); }
    (((hex >> 16) & 255) as f64 / 255.0, ((hex >> 8) & 255) as f64 / 255.0, (hex & 255) as f64 / 255.0)
}

/// Percent-encodes for a URL query/path (spaces become %20).
pub fn encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { o.push(b as char); } else { o.push_str(&format!("%{b:02X}")); }
    }
    o
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum AppId { Claude, ChatGpt, Perplexity, Sabine, Siri, Music, Notifications, Calendar, Custom(u16) }

impl AppId {
    pub const BUILTIN: [AppId; 8] = [AppId::Claude, AppId::ChatGpt, AppId::Perplexity, AppId::Sabine, AppId::Siri, AppId::Music, AppId::Notifications, AppId::Calendar];
    pub const ALL: [AppId; 8] = AppId::BUILTIN;

    /// Always in the island's list: they can be switched off but not removed.
    pub const DEFAULTS: [AppId; 5] = [AppId::Claude, AppId::Music, AppId::Notifications, AppId::Calendar, AppId::Siri];
    /// Built-in apps you add from the library (they keep their own send behaviour).
    pub const LIBRARY_BUILTINS: [AppId; 3] = [AppId::ChatGpt, AppId::Perplexity, AppId::Sabine];
    /// Everything except the defaults can be removed from the island.
    pub fn removable(self) -> bool { !AppId::DEFAULTS.contains(&self) }

    fn custom(self) -> Option<CustomApp> {
        match self { AppId::Custom(i) => REG.lock().unwrap().get(i as usize).copied(), _ => None }
    }
    pub fn is_custom(self) -> bool { matches!(self, AppId::Custom(_)) }
    pub fn action(self) -> Option<Action> { self.custom().and_then(|c| c.action) }
    pub fn url(self) -> Option<&'static str> { self.custom().and_then(|c| c.url) }
    pub fn bundle(self) -> Option<&'static str> { self.bundles().first().copied() }
    /// Shows the text field in the island: AI apps, and custom apps with a quick action.
    pub fn has_field(self) -> bool { self.is_ai() || self.action().is_some() }

    pub fn key(self) -> &'static str {
        match self {
            AppId::Custom(_) => self.custom().map(|c| c.key).unwrap_or("custom"),
            AppId::Claude => "claude", AppId::ChatGpt => "chatgpt", AppId::Perplexity => "perplexity", AppId::Sabine => "sabine", AppId::Siri => "siri",
            AppId::Music => "music", AppId::Notifications => "notifications", AppId::Calendar => "calendar",
        }
    }
    pub fn from_key(k: &str) -> Option<AppId> {
        if let Some(a) = AppId::BUILTIN.into_iter().find(|a| a.key() == k) { return Some(a); }
        if !(k.starts_with("app:") || k.starts_with("web:")) { return None; }
        if let Some(i) = REG.lock().unwrap().iter().position(|c| c.key == k) { return Some(AppId::Custom(i as u16)); }
        if let Some(e) = crate::catalog::find_by_key(k) { return Some(crate::catalog::intern_entry(e)); }
        let bundle = k.strip_prefix("app:")?;
        let name = installed_path_for(bundle)
            .and_then(|p| std::path::Path::new(&p).file_stem().map(|s| s.to_string_lossy().to_string()))
            .unwrap_or_else(|| bundle.rsplit('.').next().unwrap_or(bundle).to_string());
        Some(intern(k, &name, Some(bundle), None, None, accent_from_name(&name)))
    }

    pub fn title(self) -> &'static str {
        match self {
            AppId::Custom(_) => self.custom().map(|c| c.name).unwrap_or("App"),
            AppId::Claude => "Claude", AppId::ChatGpt => "ChatGPT", AppId::Perplexity => "Perplexity", AppId::Sabine => "Sabine", AppId::Siri => "Siri",
            AppId::Music => "Now Playing", AppId::Notifications => "Notifications", AppId::Calendar => "Calendar",
        }
    }

    /// AI apps share the ask bar (text field, screenshot, dictation, send).
    pub fn is_ai(self) -> bool { matches!(self, AppId::Claude | AppId::ChatGpt | AppId::Perplexity | AppId::Sabine | AppId::Siri) }

    /// Can this app take a screenshot along with the question?
    pub fn takes_images(self) -> bool { matches!(self, AppId::Claude | AppId::ChatGpt | AppId::Perplexity | AppId::Sabine) }

    /// Accent colour (sRGB) used for the tab highlight and send button.
    pub fn accent(self) -> (f64, f64, f64) {
        match self {
            AppId::Custom(_) => self.custom().map(|c| c.accent).unwrap_or((0.6, 0.6, 0.65)),
            AppId::Claude => (0.851, 0.467, 0.341),
            AppId::ChatGpt => (0.063, 0.639, 0.498),
            AppId::Perplexity => (0.125, 0.722, 0.804),
            AppId::Sabine => (0.486, 0.514, 0.961),
            AppId::Siri => (0.72, 0.38, 1.0),
            AppId::Music => (0.98, 0.18, 0.33),
            AppId::Notifications => (0.36, 0.55, 1.0),
            AppId::Calendar => (1.0, 0.27, 0.23),
        }
    }

    /// SF Symbol used when the app itself isn't installed (or has no bundle).
    pub fn symbol(self) -> &'static str {
        match self {
            AppId::Custom(_) => if self.bundle().is_some() { "app.fill" } else { "globe" },
            AppId::Claude => "sparkle", AppId::ChatGpt => "bubble.left.and.bubble.right.fill",
            AppId::Perplexity => "magnifyingglass.circle.fill", AppId::Sabine => "brain.head.profile", AppId::Siri => "waveform.circle.fill", AppId::Music => "music.note",
            AppId::Notifications => "bell.badge.fill", AppId::Calendar => "calendar",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            AppId::Custom(_) => self.action().map(|a| a.placeholder).unwrap_or(""),
            AppId::Claude => "Ask Claude…", AppId::ChatGpt => "Ask ChatGPT…", AppId::Perplexity => "Search with Perplexity…", AppId::Sabine => "Ask Sabine…", AppId::Siri => "Ask Siri…",
            _ => "",
        }
    }

    /// Bundle ids of the native app(s), most preferred first.
    pub fn bundles(self) -> &'static [&'static str] {
        match self {
            AppId::Custom(_) => self.custom().map(|c| c.bundles).unwrap_or(&[]),
            AppId::Claude => &["com.anthropic.claudefordesktop"],
            AppId::ChatGpt => &["com.openai.chat"],
            AppId::Perplexity => &["ai.perplexity.mac"],
            AppId::Sabine => &["com.claytonhax.sabine"],
            AppId::Siri => &["com.apple.Siri"],
            AppId::Music => &["com.apple.Music", "com.spotify.client"],
            AppId::Notifications => &[],
            AppId::Calendar => &["com.apple.iCal"],
        }
    }
}

/// Launch Services path for a bundle id, if installed.
pub fn installed_path_for(bundle: &str) -> Option<String> {
    unsafe {
        let ws = NSWorkspace::sharedWorkspace();
        ws.URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle)).and_then(|u| u.path()).map(|p| p.to_string())
    }
}

/// Path of the first installed bundle for this app, if any (Launch Services lookup, cheap).
pub fn installed_path(id: AppId) -> Option<String> {
    id.bundles().iter().find_map(|b| installed_path_for(b))
}

thread_local! { static ICONS: std::cell::RefCell<HashMap<u16, Retained<NSImage>>> = std::cell::RefCell::new(HashMap::new()); }

/// The app's real icon if installed, else None (callers fall back to `symbol()`). Custom apps cache it.
pub fn icon(id: AppId) -> Option<Retained<NSImage>> {
    if let AppId::Custom(i) = id {
        if let Some(img) = ICONS.with(|c| c.borrow().get(&i).cloned()) { return Some(img); }
    }
    let p = installed_path(id)?;
    let img = unsafe { NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&p)) };
    if let AppId::Custom(i) = id { ICONS.with(|c| { c.borrow_mut().insert(i, img.clone()); }); }
    Some(img)
}

fn open_url(u: &str) {
    unsafe {
        if let Some(url) = NSURL::URLWithString(&NSString::from_str(u)) {
            if NSWorkspace::sharedWorkspace().openURL(&url) { return; }
        }
    }
    let _ = std::process::Command::new("open").arg(u).spawn();
}

/// Opens a custom app (the app itself, else its website, else an App Store search).
pub fn open_app(id: AppId) {
    if installed_path(id).is_some() {
        if let Some(b) = id.bundle() { let _ = std::process::Command::new("open").args(["-b", b]).spawn(); return; }
    }
    if let Some(u) = id.url() { open_url(u); return; }
    open_url(&format!("macappstore://search.itunes.apple.com/WebObjects/MZSearch.woa/wa/search?q={}", encode(id.title())));
}

/// Runs a custom app's URL quick action with `text`.
pub fn run_action(id: AppId, text: &str) {
    let Some(a) = id.action() else { open_app(id); return };
    let url = a.template.replace("{q}", &encode(text));
    let web = url.starts_with("http://") || url.starts_with("https://");
    if web || installed_path(id).is_some() { open_url(&url); } else { open_app(id); }
}
