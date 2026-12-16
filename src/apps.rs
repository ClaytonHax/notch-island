//! The apps that can live in the island, in one place: ids, names, icons, availability.

use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_foundation::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum AppId { Claude, ChatGpt, Perplexity, Siri, Music, Notifications, Calendar }

impl AppId {
    pub const ALL: [AppId; 7] = [AppId::Claude, AppId::ChatGpt, AppId::Perplexity, AppId::Siri, AppId::Music, AppId::Notifications, AppId::Calendar];

    pub fn key(self) -> &'static str {
        match self {
            AppId::Claude => "claude", AppId::ChatGpt => "chatgpt", AppId::Perplexity => "perplexity", AppId::Siri => "siri",
            AppId::Music => "music", AppId::Notifications => "notifications", AppId::Calendar => "calendar",
        }
    }
    pub fn from_key(k: &str) -> Option<AppId> { AppId::ALL.into_iter().find(|a| a.key() == k) }

    pub fn title(self) -> &'static str {
        match self {
            AppId::Claude => "Claude", AppId::ChatGpt => "ChatGPT", AppId::Perplexity => "Perplexity", AppId::Siri => "Siri",
            AppId::Music => "Now Playing", AppId::Notifications => "Notifications", AppId::Calendar => "Calendar",
        }
    }

    /// AI apps share the ask bar (text field, screenshot, dictation, send).
    pub fn is_ai(self) -> bool { matches!(self, AppId::Claude | AppId::ChatGpt | AppId::Perplexity | AppId::Siri) }

    /// Can this app take a screenshot along with the question?
    pub fn takes_images(self) -> bool { matches!(self, AppId::Claude | AppId::ChatGpt | AppId::Perplexity) }

    /// Accent colour (sRGB) used for the tab highlight and send button.
    pub fn accent(self) -> (f64, f64, f64) {
        match self {
            AppId::Claude => (0.851, 0.467, 0.341),
            AppId::ChatGpt => (0.063, 0.639, 0.498),
            AppId::Perplexity => (0.125, 0.722, 0.804),
            AppId::Siri => (0.72, 0.38, 1.0),
            AppId::Music => (0.98, 0.18, 0.33),
            AppId::Notifications => (0.36, 0.55, 1.0),
            AppId::Calendar => (1.0, 0.27, 0.23),
        }
    }

    /// SF Symbol used when the app itself isn't installed (or has no bundle).
    pub fn symbol(self) -> &'static str {
        match self {
            AppId::Claude => "sparkle", AppId::ChatGpt => "bubble.left.and.bubble.right.fill",
            AppId::Perplexity => "magnifyingglass.circle.fill", AppId::Siri => "waveform.circle.fill", AppId::Music => "music.note",
            AppId::Notifications => "bell.badge.fill", AppId::Calendar => "calendar",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            AppId::Claude => "Ask Claude…", AppId::ChatGpt => "Ask ChatGPT…", AppId::Perplexity => "Search with Perplexity…", AppId::Siri => "Ask Siri…",
            _ => "",
        }
    }

    /// Bundle ids of the native app(s), most preferred first.
    pub fn bundles(self) -> &'static [&'static str] {
        match self {
            AppId::Claude => &["com.anthropic.claudefordesktop"],
            AppId::ChatGpt => &["com.openai.chat"],
            AppId::Perplexity => &["ai.perplexity.mac"],
            AppId::Siri => &["com.apple.Siri"],
            AppId::Music => &["com.apple.Music", "com.spotify.client"],
            AppId::Notifications => &[],
            AppId::Calendar => &["com.apple.iCal"],
        }
    }
}

/// Path of the first installed bundle for this app, if any (Launch Services lookup, cheap).
pub fn installed_path(id: AppId) -> Option<String> {
    unsafe {
        let ws = NSWorkspace::sharedWorkspace();
        for b in id.bundles() {
            if let Some(url) = ws.URLForApplicationWithBundleIdentifier(&NSString::from_str(b)) {
                if let Some(p) = url.path() { return Some(p.to_string()); }
            }
        }
        None
    }
}

/// The app's real icon if installed, else None (callers fall back to `symbol()`).
pub fn icon(id: AppId) -> Option<Retained<NSImage>> {
    let p = installed_path(id)?;
    unsafe { Some(NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&p))) }
}
