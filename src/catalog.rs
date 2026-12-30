//! The app catalog: a curated table (Apple apps, big third-party apps, web services) merged with
//! every app found on this Mac. Scanning only ever happens on a background thread, when the
//! library window opens.

use crate::apps::{self, Action, AppId};
use objc2::rc::autoreleasepool;
use objc2::{msg_send, runtime::AnyObject};
use objc2_foundation::*;
use std::collections::HashSet;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Cat { Comm, Mail, Prod, Notes, Music, Video, Social, Dev, Design, Browser, Fin, Util, Ai, Games, Shop, Travel, News, Edu, Health, Sys }

impl Cat {
    pub const ALL: [Cat; 20] = [Cat::Comm, Cat::Mail, Cat::Prod, Cat::Notes, Cat::Music, Cat::Video, Cat::Social, Cat::Dev, Cat::Design, Cat::Browser,
        Cat::Fin, Cat::Util, Cat::Ai, Cat::Games, Cat::Shop, Cat::Travel, Cat::News, Cat::Edu, Cat::Health, Cat::Sys];
    pub fn label(self) -> &'static str {
        match self {
            Cat::Comm => "Communication", Cat::Mail => "Mail", Cat::Prod => "Productivity", Cat::Notes => "Notes & Writing", Cat::Music => "Music & Audio",
            Cat::Video => "Video", Cat::Social => "Social", Cat::Dev => "Developer", Cat::Design => "Design", Cat::Browser => "Browsers",
            Cat::Fin => "Finance", Cat::Util => "Utilities", Cat::Ai => "AI", Cat::Games => "Games", Cat::Shop => "Shopping", Cat::Travel => "Travel",
            Cat::News => "News & Reading", Cat::Edu => "Education", Cat::Health => "Health", Cat::Sys => "System",
        }
    }
    /// Maps an Info.plist LSApplicationCategoryType.
    pub fn from_ls(s: &str) -> Cat {
        let s = s.to_lowercase();
        let t = s.rsplit("app-category.").next().unwrap_or(&s);
        if t.contains("games") { return Cat::Games; }
        match t {
            "social-networking" => Cat::Social, "productivity" | "business" => Cat::Prod, "developer-tools" => Cat::Dev, "music" => Cat::Music,
            "video" | "entertainment" => Cat::Video, "graphics-design" | "photography" => Cat::Design, "finance" => Cat::Fin,
            "education" | "reference" => Cat::Edu, "healthcare-fitness" | "medical" | "sports" => Cat::Health, "news" | "books" => Cat::News,
            "navigation" | "travel" => Cat::Travel, "food-and-drink" | "shopping" => Cat::Shop, _ => Cat::Util,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Entry {
    pub name: &'static str,
    /// Bundle id, "" when unsure or web-only.
    pub bundle: &'static str,
    /// Web URL, "" when none.
    pub url: &'static str,
    pub cat: Cat,
    pub action: Option<Action>,
    /// 0xRRGGBB, 0 = derive from the name.
    pub accent: u32,
}

pub fn slug(name: &str) -> String {
    let mut o = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() { o.push(c.to_ascii_lowercase()); } else if c == '+' { o.push_str("plus"); } else if !o.ends_with('-') && !o.is_empty() { o.push('-'); }
    }
    o.trim_end_matches('-').to_string()
}

impl Entry {
    pub fn key(&self) -> String { if self.bundle.is_empty() { format!("web:{}", slug(self.name)) } else { format!("app:{}", self.bundle) } }
    pub fn url(&self) -> Option<&'static str> { if self.url.is_empty() { None } else { Some(self.url) } }
}

pub fn find_by_key(k: &str) -> Option<&'static Entry> {
    if let Some(b) = k.strip_prefix("app:") { return CURATED.iter().find(|e| e.bundle == b); }
    let s = k.strip_prefix("web:")?;
    CURATED.iter().find(|e| e.bundle.is_empty() && slug(e.name) == s)
}

pub fn intern_entry(e: &'static Entry) -> AppId {
    apps::intern(&e.key(), e.name, if e.bundle.is_empty() { None } else { Some(e.bundle) }, e.url(), e.action, apps::accent_from_hex(e.accent, e.name))
}

/// Bundles that already exist as built-in island apps (hidden from the library).
pub const BUILTIN_BUNDLES: [&str; 7] = ["com.claytonhax.sabine", "com.anthropic.claudefordesktop", "com.openai.chat", "ai.perplexity.mac", "com.apple.Siri", "com.apple.iCal", "com.clayton.dynamicisland"];

macro_rules! e {
    ($n:expr, $b:expr, $u:expr, $c:ident, $a:expr, $col:expr) => { Entry { name: $n, bundle: $b, url: $u, cat: Cat::$c, action: $a, accent: $col } };
}
macro_rules! s { ($t:expr, $p:expr) => { Some(Action { template: $t, placeholder: $p }) }; }
const NO: Option<Action> = None;
const OPEN: Option<Action> = None;
const MAILTO: Option<Action> = Some(Action { template: "mailto:?body={q}", placeholder: "New email…" });

pub static CURATED: &[Entry] = &[
    // ---- AI ----
    e!("Gemini", "", "https://gemini.google.com", Ai, s!("https://gemini.google.com/app?q={q}", "Ask Gemini…"), 0x4C8BF5),
    e!("Microsoft Copilot", "", "https://copilot.microsoft.com", Ai, s!("https://copilot.microsoft.com/?q={q}", "Ask Copilot…"), 0x2F6FEB),
    e!("Grok", "", "https://grok.com", Ai, s!("https://grok.com/?q={q}", "Ask Grok…"), 0x8A8A8A),
    e!("Le Chat", "", "https://chat.mistral.ai", Ai, s!("https://chat.mistral.ai/chat?q={q}", "Ask Le Chat…"), 0xFA5310),
    e!("DeepSeek", "", "https://chat.deepseek.com", Ai, NO, 0x4D6BFE),
    e!("Poe", "", "https://poe.com", Ai, NO, 0x6B4EFF),
    e!("Character.AI", "", "https://character.ai", Ai, NO, 0x6A6AFF),
    e!("Midjourney", "", "https://www.midjourney.com", Ai, NO, 0x9A9AF0),
    e!("NotebookLM", "", "https://notebooklm.google.com", Ai, NO, 0x4F8BEA),
    e!("Hugging Face", "", "https://huggingface.co", Ai, s!("https://huggingface.co/search/full-text?q={q}", "Search Hugging Face…"), 0xFFD21E),
    e!("Cursor", "com.todesktop.230313mzl4w4u92", "https://cursor.com", Ai, NO, 0x9A9A9A),
    e!("Windsurf", "com.exafunction.windsurf", "https://windsurf.com", Ai, NO, 0x2DB67C),
    e!("Ollama", "com.electron.ollama", "https://ollama.com", Ai, NO, 0xB0B0B0),
    e!("LM Studio", "ai.elementlabs.lmstudio", "https://lmstudio.ai", Ai, NO, 0x6D5EF5),
    e!("MacWhisper", "com.goodsnooze.MacWhisper", "https://goodsnooze.gumroad.com/l/macwhisper", Ai, NO, 0),
    e!("Superwhisper", "com.superduper.superwhisper", "https://superwhisper.com", Ai, NO, 0),
    e!("You.com", "", "https://you.com", Ai, s!("https://you.com/search?q={q}", "Search You.com…"), 0),
    e!("Pi", "", "https://pi.ai", Ai, NO, 0xF2A65A),
    e!("Phind", "", "https://www.phind.com", Ai, s!("https://www.phind.com/search?q={q}", "Ask Phind…"), 0),
    e!("ElevenLabs", "", "https://elevenlabs.io", Ai, NO, 0),
    e!("Suno", "", "https://suno.com", Ai, NO, 0),
    e!("Runway", "", "https://runwayml.com", Ai, NO, 0),
    e!("Replit", "", "https://replit.com", Ai, NO, 0xF26207),
    e!("v0", "", "https://v0.dev", Ai, NO, 0xAAAAAA),
    e!("Lovable", "", "https://lovable.dev", Ai, NO, 0xFF4F8B),
    e!("Bolt", "", "https://bolt.new", Ai, NO, 0),
    e!("Otter", "", "https://otter.ai", Ai, NO, 0x2F6FEB),
    e!("Fireflies", "", "https://fireflies.ai", Ai, NO, 0),
    e!("Descript", "", "https://www.descript.com", Ai, NO, 0),
    e!("Kagi", "", "https://kagi.com", Ai, s!("https://kagi.com/search?q={q}", "Search Kagi…"), 0xFFB319),
    // ---- Communication ----
    e!("WhatsApp", "net.whatsapp.WhatsApp", "https://web.whatsapp.com", Comm, s!("whatsapp://send?text={q}", "Message on WhatsApp…"), 0x25D366),
    e!("Messages", "com.apple.MobileSMS", "", Comm, s!("sms:&body={q}", "New message…"), 0x34C759),
    e!("FaceTime", "com.apple.FaceTime", "", Comm, NO, 0x34C759),
    e!("Telegram", "ru.keepcoder.Telegram", "https://web.telegram.org", Comm, s!("tg://msg?text={q}", "Message on Telegram…"), 0x2AABEE),
    e!("Telegram Desktop", "org.telegram.desktop", "", Comm, s!("tg://msg?text={q}", "Message on Telegram…"), 0x2AABEE),
    e!("Signal", "org.whispersystems.signal-desktop", "https://signal.org", Comm, NO, 0x3A76F0),
    e!("Slack", "com.tinyspeck.slackmacgap", "https://app.slack.com", Comm, NO, 0x611F69),
    e!("Discord", "com.hnc.Discord", "https://discord.com/app", Comm, NO, 0x5865F2),
    e!("Microsoft Teams", "com.microsoft.teams2", "https://teams.microsoft.com", Comm, NO, 0x5B5FC7),
    e!("Microsoft Teams (classic)", "com.microsoft.teams", "", Comm, NO, 0x5B5FC7),
    e!("Zoom", "us.zoom.xos", "https://zoom.us/join", Comm, NO, 0x0B5CFF),
    e!("Messenger", "", "https://www.messenger.com", Comm, NO, 0x0A7CFF),
    e!("Skype", "com.skype.skype", "https://web.skype.com", Comm, NO, 0x00AFF0),
    e!("WeChat", "com.tencent.xinWeChat", "https://web.wechat.com", Comm, NO, 0x07C160),
    e!("LINE", "jp.naver.line.mac", "", Comm, NO, 0x06C755),
    e!("Viber", "com.viber.osx", "", Comm, NO, 0x7360F2),
    e!("Element", "im.riot.app", "https://app.element.io", Comm, NO, 0x0DBD8B),
    e!("Webex", "Cisco-Systems.Spark", "https://web.webex.com", Comm, NO, 0x00BCEB),
    e!("Google Meet", "", "https://meet.google.com", Comm, NO, 0x00897B),
    e!("Google Chat", "", "https://chat.google.com", Comm, NO, 0x00AC47),
    e!("Zulip", "org.zulip.zulip-electron", "", Comm, NO, 0x6492FE),
    e!("Mattermost", "com.mattermost.desktop", "", Comm, NO, 0x1E325C),
    e!("Rocket.Chat", "chat.rocket", "", Comm, NO, 0xF5455C),
    e!("Loom", "com.loom.desktop", "https://www.loom.com", Comm, NO, 0x625DF5),
    e!("Texts", "", "https://texts.com", Comm, NO, 0),
    e!("Beeper", "", "https://www.beeper.com", Comm, NO, 0),
    e!("Whereby", "", "https://whereby.com", Comm, NO, 0),
    e!("Google Voice", "", "https://voice.google.com", Comm, NO, 0x1A73E8),
    e!("Twilio", "", "https://www.twilio.com/console", Comm, NO, 0xF22F46),
    // ---- Mail ----
    e!("Mail", "com.apple.mail", "", Mail, MAILTO, 0x3B9BF5),
    e!("Gmail", "", "https://mail.google.com", Mail, s!("https://mail.google.com/mail/u/0/#search/{q}", "Search Gmail…"), 0xEA4335),
    e!("Outlook (web)", "", "https://outlook.live.com/mail", Mail, NO, 0x0A64D2),
    e!("Outlook", "com.microsoft.Outlook", "https://outlook.office.com", Mail, MAILTO, 0x0A64D2),
    e!("Spark", "com.readdle.SparkMac", "https://sparkmailapp.com", Mail, MAILTO, 0x1BA0F2),
    e!("Airmail", "it.bloop.airmail2", "https://airmailapp.com", Mail, MAILTO, 0x3478F6),
    e!("Mimestream", "com.mimestream.Mimestream", "https://mimestream.com", Mail, MAILTO, 0xE8554E),
    e!("Thunderbird", "org.mozilla.thunderbird", "https://www.thunderbird.net", Mail, MAILTO, 0x0A84FF),
    e!("Proton Mail", "ch.protonmail.desktop", "https://mail.proton.me", Mail, MAILTO, 0x6D4AFF),
    e!("Superhuman", "", "https://mail.superhuman.com", Mail, NO, 0),
    e!("HEY", "", "https://app.hey.com", Mail, NO, 0xF7B500),
    e!("Yahoo Mail", "", "https://mail.yahoo.com", Mail, NO, 0x6001D2),
    e!("iCloud Mail", "", "https://www.icloud.com/mail", Mail, NO, 0x3B9BF5),
    e!("Fastmail", "", "https://app.fastmail.com", Mail, NO, 0x3C6EBC),
    e!("Tuta", "", "https://app.tuta.com", Mail, NO, 0xB3262E),
    // ---- Productivity ----
    e!("Reminders", "com.apple.reminders", "", Prod, NO, 0xFF9F0A),
    e!("Things", "com.culturedcode.ThingsMac", "https://culturedcode.com/things", Prod, s!("things:///add?title={q}", "New to-do in Things…"), 0x2F6FED),
    e!("Todoist", "com.todoist.mac.Todoist", "https://app.todoist.com", Prod, s!("todoist://addtask?content={q}", "New task in Todoist…"), 0xE44332),
    e!("TickTick", "", "https://ticktick.com", Prod, NO, 0x4772FA),
    e!("OmniFocus", "com.omnigroup.OmniFocus4", "https://www.omnigroup.com/omnifocus", Prod, NO, 0x6D5BD0),
    e!("Fantastical", "com.flexibits.fantastical2.mac", "https://flexibits.com/fantastical", Prod, NO, 0xE8453C),
    e!("Notion Calendar", "", "https://calendar.notion.so", Prod, NO, 0x3478F6),
    e!("Google Calendar", "", "https://calendar.google.com", Prod, NO, 0x4285F4),
    e!("Outlook Calendar", "", "https://outlook.live.com/calendar", Prod, NO, 0x0A64D2),
    e!("Calendly", "", "https://calendly.com", Prod, NO, 0x006BFF),
    e!("Linear", "com.linear", "https://linear.app", Prod, NO, 0x5E6AD2),
    e!("Asana", "", "https://app.asana.com", Prod, NO, 0xF06A6A),
    e!("Trello", "", "https://trello.com", Prod, NO, 0x0C66E4),
    e!("ClickUp", "", "https://app.clickup.com", Prod, NO, 0x7B68EE),
    e!("monday.com", "", "https://monday.com", Prod, NO, 0xFF3D57),
    e!("Jira", "", "https://www.atlassian.com/software/jira", Prod, NO, 0x0C66E4),
    e!("Confluence", "", "https://www.atlassian.com/software/confluence", Prod, NO, 0x1868DB),
    e!("Basecamp", "", "https://3.basecamp.com", Prod, NO, 0x1D2D35),
    e!("Airtable", "", "https://airtable.com", Prod, NO, 0xFCB400),
    e!("Coda", "", "https://coda.io", Prod, NO, 0xF46A54),
    e!("Microsoft Word", "com.microsoft.Word", "https://www.office.com/launch/word", Prod, NO, 0x2B579A),
    e!("Microsoft Excel", "com.microsoft.Excel", "https://www.office.com/launch/excel", Prod, NO, 0x217346),
    e!("Microsoft PowerPoint", "com.microsoft.Powerpoint", "https://www.office.com/launch/powerpoint", Prod, NO, 0xD24726),
    e!("OneDrive", "com.microsoft.OneDrive", "https://onedrive.live.com", Prod, NO, 0x0A64D2),
    e!("Pages", "com.apple.iWork.Pages", "", Prod, NO, 0xF59E0B),
    e!("Numbers", "com.apple.iWork.Numbers", "", Prod, NO, 0x34C759),
    e!("Keynote", "com.apple.iWork.Keynote", "", Prod, NO, 0x0A84FF),
    e!("Google Docs", "", "https://docs.google.com", Prod, NO, 0x4285F4),
    e!("Google Sheets", "", "https://sheets.google.com", Prod, NO, 0x0F9D58),
    e!("Google Slides", "", "https://slides.google.com", Prod, NO, 0xF4B400),
    e!("Google Drive", "", "https://drive.google.com", Prod, s!("https://drive.google.com/drive/search?q={q}", "Search Drive…"), 0x1FA463),
    e!("Dropbox", "com.getdropbox.dropbox", "https://www.dropbox.com", Prod, NO, 0x0061FF),
    e!("Box", "", "https://app.box.com", Prod, NO, 0x0061D5),
    e!("Miro", "", "https://miro.com/app", Prod, NO, 0xFFD02F),
    e!("Whimsical", "", "https://whimsical.com", Prod, NO, 0),
    e!("Excalidraw", "", "https://excalidraw.com", Prod, NO, 0x6965DB),
    e!("Lucidchart", "", "https://lucid.app", Prod, NO, 0xF97B2B),
    e!("draw.io", "com.jgraph.drawio.desktop", "https://app.diagrams.net", Prod, NO, 0xF08705),
    e!("Toggl Track", "", "https://track.toggl.com", Prod, NO, 0xE57CD8),
    e!("Clockify", "", "https://app.clockify.me", Prod, NO, 0x03A9F4),
    e!("Harvest", "", "https://www.getharvest.com", Prod, NO, 0xFA5D00),
    e!("Zapier", "", "https://zapier.com/app", Prod, NO, 0xFF4F00),
    e!("IFTTT", "", "https://ifttt.com", Prod, NO, 0),
    e!("Shortcuts", "com.apple.shortcuts", "", Prod, NO, 0xFF6B6B),
    e!("Freeform", "com.apple.freeform", "", Prod, NO, 0xFFCC00),
    e!("Stickies", "com.apple.Stickies", "", Prod, NO, 0xFFD60A),
    e!("Contacts", "com.apple.AddressBook", "", Prod, NO, 0xB48A6A),
    e!("Alfred", "com.runningwithcrayons.Alfred", "https://www.alfredapp.com", Prod, NO, 0x6B5CC9),
    e!("Raycast", "com.raycast.macos", "https://www.raycast.com", Prod, NO, 0xFF6363),
    e!("Hazel", "com.noodlesoft.Hazel", "https://www.noodlesoft.com", Prod, NO, 0),
    e!("Anytype", "io.anytype.desktop", "https://anytype.io", Prod, NO, 0),
    e!("Slite", "", "https://slite.com", Prod, NO, 0),
    e!("Height", "", "https://height.app", Prod, NO, 0),
    // ---- Notes & Writing ----
    e!("Notes", "com.apple.Notes", "", Notes, NO, 0xFFD60A),
    e!("Notion", "notion.id", "https://www.notion.so", Notes, NO, 0xB8B8B8),
    e!("Obsidian", "md.obsidian", "https://obsidian.md", Notes, s!("obsidian://new?content={q}", "New note in Obsidian…"), 0x7C3AED),
    e!("Bear", "net.shinyfrog.bear", "https://bear.app", Notes, s!("bear://x-callback-url/create?text={q}", "New note in Bear…"), 0xE8453C),
    e!("Craft", "com.lukilabs.lukiapp", "https://www.craft.do", Notes, NO, 0x6F5BFF),
    e!("Drafts", "com.agiletortoise.Drafts-OSX", "https://getdrafts.com", Notes, s!("drafts://create?text={q}", "New draft…"), 0x2EA7F5),
    e!("Evernote", "com.evernote.Evernote", "https://evernote.com", Notes, NO, 0x00A82D),
    e!("Joplin", "net.cozic.joplin-desktop", "https://joplinapp.org", Notes, NO, 0x1071D3),
    e!("Logseq", "com.electron.logseq", "https://logseq.com", Notes, NO, 0x1B6E8F),
    e!("Day One", "com.bloombuilt.dayone-mac", "https://dayoneapp.com", Notes, NO, 0x44C0FF),
    e!("iA Writer", "pro.writer.mac", "https://ia.net/writer", Notes, NO, 0x2F9BFF),
    e!("Ulysses", "com.ulyssesapp.mac", "https://ulysses.app", Notes, NO, 0xF5C400),
    e!("Scrivener", "com.literatureandlatte.scrivener3", "https://www.literatureandlatte.com/scrivener", Notes, NO, 0),
    e!("Typora", "abnerworks.Typora", "https://typora.io", Notes, NO, 0),
    e!("Simplenote", "com.automattic.SimplenoteMac", "https://simplenote.com", Notes, NO, 0x3361CC),
    e!("Standard Notes", "com.standardnotes.standardnotes", "https://standardnotes.com", Notes, NO, 0x086DD6),
    e!("OneNote", "com.microsoft.onenote.mac", "https://www.onenote.com", Notes, NO, 0x7719AA),
    e!("TextEdit", "com.apple.TextEdit", "", Notes, NO, 0x8E8E93),
    e!("Journal", "com.apple.journal", "", Notes, NO, 0xFF9F0A),
    e!("Roam Research", "", "https://roamresearch.com", Notes, NO, 0),
    e!("Reflect", "", "https://reflect.app", Notes, NO, 0),
    e!("Mem", "", "https://mem.ai", Notes, NO, 0),
    e!("Tana", "", "https://app.tana.inc", Notes, NO, 0),
    e!("Capacities", "", "https://capacities.io", Notes, NO, 0),
    e!("Heptabase", "", "https://heptabase.com", Notes, NO, 0),
    e!("Medium", "", "https://medium.com", Notes, s!("https://medium.com/search?q={q}", "Search Medium…"), 0x9A9A9A),
    e!("Substack", "", "https://substack.com", Notes, NO, 0xFF6719),
    e!("Ghost", "", "https://ghost.org", Notes, NO, 0),
    e!("WordPress", "", "https://wordpress.com", Notes, NO, 0x3858E9),
    e!("Grammarly", "", "https://app.grammarly.com", Notes, NO, 0x15C39A),
    e!("DeepL", "", "https://www.deepl.com/translator", Notes, s!("https://www.deepl.com/translator#auto/en/{q}", "Translate with DeepL…"), 0x0F2B46),
    e!("Google Translate", "", "https://translate.google.com", Notes, s!("https://translate.google.com/?text={q}", "Translate…"), 0x4285F4),
    // ---- Music & Audio ----
    e!("Music", "com.apple.Music", "", Music, s!("https://music.apple.com/search?term={q}", "Search Apple Music…"), 0xFA2D48),
    e!("Spotify", "com.spotify.client", "https://open.spotify.com", Music, s!("spotify:search:{q}", "Search Spotify…"), 0x1DB954),
    e!("Podcasts", "com.apple.podcasts", "", Music, s!("https://podcasts.apple.com/search?term={q}", "Search podcasts…"), 0x9B5DE5),
    e!("YouTube Music", "", "https://music.youtube.com", Music, s!("https://music.youtube.com/search?q={q}", "Search YouTube Music…"), 0xFF0033),
    e!("SoundCloud", "", "https://soundcloud.com", Music, s!("https://soundcloud.com/search?q={q}", "Search SoundCloud…"), 0xFF5500),
    e!("Tidal", "com.tidal.desktop", "https://listen.tidal.com", Music, NO, 0xAAAAAA),
    e!("Deezer", "", "https://www.deezer.com", Music, s!("https://www.deezer.com/search/{q}", "Search Deezer…"), 0xA238FF),
    e!("Amazon Music", "com.amazon.music", "https://music.amazon.com", Music, NO, 0x25D1DA),
    e!("Pandora", "", "https://www.pandora.com", Music, s!("https://www.pandora.com/search/{q}", "Search Pandora…"), 0x3668FF),
    e!("Bandcamp", "", "https://bandcamp.com", Music, s!("https://bandcamp.com/search?q={q}", "Search Bandcamp…"), 0x1DA0C3),
    e!("Genius", "", "https://genius.com", Music, s!("https://genius.com/search?q={q}", "Search lyrics on Genius…"), 0xFFFF64),
    e!("Last.fm", "", "https://www.last.fm", Music, s!("https://www.last.fm/search?q={q}", "Search Last.fm…"), 0xD51007),
    e!("Shazam", "", "https://www.shazam.com", Music, NO, 0x0F88FE),
    e!("Audible", "", "https://www.audible.com", Music, s!("https://www.audible.com/search?keywords={q}", "Search Audible…"), 0xF8991D),
    e!("Overcast", "", "https://overcast.fm", Music, NO, 0xFC7E0F),
    e!("Pocket Casts", "", "https://pocketcasts.com", Music, NO, 0xF43E37),
    e!("VLC", "org.videolan.vlc", "https://www.videolan.org/vlc", Music, NO, 0xFF8800),
    e!("Audacity", "org.audacityteam.audacity", "https://www.audacityteam.org", Music, NO, 0x0000CC),
    e!("Ableton Live", "com.ableton.live", "https://www.ableton.com", Music, NO, 0),
    e!("GarageBand", "com.apple.garageband10", "", Music, NO, 0xFF8A00),
    e!("Logic Pro", "com.apple.logic10", "", Music, NO, 0x8E8E93),
    e!("Swinsian", "com.swinsian.Swinsian", "", Music, NO, 0),
    e!("Voice Memos", "com.apple.VoiceMemos", "", Music, NO, 0xFF453A),
    // ---- Video ----
    e!("YouTube", "", "https://www.youtube.com", Video, s!("https://www.youtube.com/results?search_query={q}", "Search YouTube…"), 0xFF0000),
    e!("Netflix", "", "https://www.netflix.com", Video, s!("https://www.netflix.com/search?q={q}", "Search Netflix…"), 0xE50914),
    e!("Prime Video", "", "https://www.primevideo.com", Video, s!("https://www.amazon.com/s?k={q}&i=instant-video", "Search Prime Video…"), 0x00A8E1),
    e!("Disney+", "", "https://www.disneyplus.com", Video, NO, 0x113CCF),
    e!("Hulu", "", "https://www.hulu.com", Video, s!("https://www.hulu.com/search?q={q}", "Search Hulu…"), 0x1CE783),
    e!("Max", "", "https://www.max.com", Video, NO, 0x002BE7),
    e!("Apple TV", "com.apple.TV", "https://tv.apple.com", Video, NO, 0x8E8E93),
    e!("Paramount+", "", "https://www.paramountplus.com", Video, NO, 0x0064FF),
    e!("Peacock", "", "https://www.peacocktv.com", Video, NO, 0),
    e!("Tubi", "", "https://tubitv.com", Video, NO, 0xFA382F),
    e!("Crunchyroll", "", "https://www.crunchyroll.com", Video, s!("https://www.crunchyroll.com/search?q={q}", "Search Crunchyroll…"), 0xF47521),
    e!("Twitch", "", "https://www.twitch.tv", Video, s!("https://www.twitch.tv/search?term={q}", "Search Twitch…"), 0x9146FF),
    e!("Vimeo", "", "https://vimeo.com", Video, s!("https://vimeo.com/search?q={q}", "Search Vimeo…"), 0x1AB7EA),
    e!("Dailymotion", "", "https://www.dailymotion.com", Video, NO, 0),
    e!("Rumble", "", "https://rumble.com", Video, NO, 0x85C742),
    e!("Plex", "", "https://app.plex.tv", Video, NO, 0xE5A00D),
    e!("IMDb", "", "https://www.imdb.com", Video, s!("https://www.imdb.com/find/?q={q}", "Search IMDb…"), 0xF5C518),
    e!("Rotten Tomatoes", "", "https://www.rottentomatoes.com", Video, s!("https://www.rottentomatoes.com/search?search={q}", "Search Rotten Tomatoes…"), 0xFA320A),
    e!("Letterboxd", "", "https://letterboxd.com", Video, s!("https://letterboxd.com/search/{q}/", "Search Letterboxd…"), 0x00E054),
    e!("IINA", "com.colliderli.iina", "https://iina.io", Video, NO, 0),
    e!("Infuse", "com.firecore.infuse", "https://firecore.com/infuse", Video, NO, 0xFF8A1F),
    e!("QuickTime Player", "com.apple.QuickTimePlayerX", "", Video, NO, 0x0A84FF),
    e!("OBS Studio", "com.obsproject.obs-studio", "https://obsproject.com", Video, NO, 0x9A9A9A),
    e!("DaVinci Resolve", "com.blackmagic-design.DaVinciResolve", "https://www.blackmagicdesign.com/products/davinciresolve", Video, NO, 0),
    e!("Final Cut Pro", "com.apple.FinalCut", "", Video, NO, 0xB05CFF),
    e!("iMovie", "com.apple.iMovieApp", "", Video, NO, 0x8E5CF7),
    e!("Photos", "com.apple.Photos", "", Video, NO, 0xFF9F0A),
    // ---- Social ----
    e!("X", "", "https://x.com", Social, s!("https://x.com/search?q={q}", "Search X…"), 0xB0B0B0),
    e!("Instagram", "", "https://www.instagram.com", Social, NO, 0xE1306C),
    e!("Facebook", "", "https://www.facebook.com", Social, s!("https://www.facebook.com/search/top?q={q}", "Search Facebook…"), 0x1877F2),
    e!("TikTok", "", "https://www.tiktok.com", Social, s!("https://www.tiktok.com/search?q={q}", "Search TikTok…"), 0xFE2C55),
    e!("Reddit", "", "https://www.reddit.com", Social, s!("https://www.reddit.com/search/?q={q}", "Search Reddit…"), 0xFF4500),
    e!("LinkedIn", "", "https://www.linkedin.com", Social, s!("https://www.linkedin.com/search/results/all/?keywords={q}", "Search LinkedIn…"), 0x0A66C2),
    e!("Pinterest", "", "https://www.pinterest.com", Social, s!("https://www.pinterest.com/search/pins/?q={q}", "Search Pinterest…"), 0xE60023),
    e!("Snapchat", "", "https://web.snapchat.com", Social, NO, 0xFFFC00),
    e!("Threads", "", "https://www.threads.net", Social, NO, 0xB0B0B0),
    e!("Bluesky", "", "https://bsky.app", Social, s!("https://bsky.app/search?q={q}", "Search Bluesky…"), 0x1185FE),
    e!("Mastodon", "", "https://joinmastodon.org", Social, NO, 0x6364FF),
    e!("Tumblr", "", "https://www.tumblr.com", Social, s!("https://www.tumblr.com/search/{q}", "Search Tumblr…"), 0x36465D),
    e!("Tinder", "", "https://tinder.com", Social, NO, 0xFE3C72),
    e!("Bumble", "", "https://bumble.com", Social, NO, 0xFFC629),
    e!("Hinge", "", "https://hinge.co", Social, NO, 0),
    e!("Quora", "", "https://www.quora.com", Social, s!("https://www.quora.com/search?q={q}", "Search Quora…"), 0xB92B27),
    e!("Hacker News", "", "https://news.ycombinator.com", Social, s!("https://hn.algolia.com/?q={q}", "Search Hacker News…"), 0xFF6600),
    e!("Product Hunt", "", "https://www.producthunt.com", Social, s!("https://www.producthunt.com/search?q={q}", "Search Product Hunt…"), 0xDA552F),
    e!("Nextdoor", "", "https://nextdoor.com", Social, NO, 0x8ED500),
    e!("Goodreads", "", "https://www.goodreads.com", Social, s!("https://www.goodreads.com/search?q={q}", "Search Goodreads…"), 0x8B6D49),
    e!("Flickr", "", "https://www.flickr.com", Social, s!("https://www.flickr.com/search/?text={q}", "Search Flickr…"), 0xFF0084),
    e!("Behance", "", "https://www.behance.net", Social, s!("https://www.behance.net/search/projects?search={q}", "Search Behance…"), 0x1769FF),
    e!("Dribbble", "", "https://dribbble.com", Social, s!("https://dribbble.com/search/{q}", "Search Dribbble…"), 0xEA4C89),
    e!("Lemmy", "", "https://join-lemmy.org", Social, NO, 0),
    e!("Strava", "", "https://www.strava.com", Social, NO, 0xFC4C02),
    e!("Yelp", "", "https://www.yelp.com", Social, s!("https://www.yelp.com/search?find_desc={q}", "Search Yelp…"), 0xD32323),
    e!("Meetup", "", "https://www.meetup.com", Social, NO, 0xED1C40),
    e!("Eventbrite", "", "https://www.eventbrite.com", Social, s!("https://www.eventbrite.com/d/online/{q}/", "Search events…"), 0xF05537),
    // ---- Developer ----
    e!("Xcode", "com.apple.dt.Xcode", "", Dev, NO, 0x1C8EF9),
    e!("Simulator", "com.apple.iphonesimulator", "", Dev, NO, 0x8E8E93),
    e!("Instruments", "com.apple.dt.Instruments", "", Dev, NO, 0xFF9F0A),
    e!("Terminal", "com.apple.Terminal", "", Dev, NO, 0x8E8E93),
    e!("ARTEX", "", "http://localhost:8787", Dev, NO, 0x6B34DB),
    e!("Visual Studio Code", "com.microsoft.VSCode", "https://code.visualstudio.com", Dev, NO, 0x2F80ED),
    e!("Zed", "dev.zed.Zed", "https://zed.dev", Dev, NO, 0x2F9BFF),
    e!("Sublime Text", "com.sublimetext.4", "https://www.sublimetext.com", Dev, NO, 0xFF9800),
    e!("Nova", "com.panic.Nova", "https://nova.app", Dev, NO, 0x8B7FFF),
    e!("BBEdit", "com.barebones.bbedit", "https://www.barebones.com/products/bbedit", Dev, NO, 0),
    e!("IntelliJ IDEA", "com.jetbrains.intellij", "https://www.jetbrains.com/idea", Dev, NO, 0xFE315D),
    e!("IntelliJ IDEA CE", "com.jetbrains.intellij.ce", "", Dev, NO, 0xFE315D),
    e!("PyCharm", "com.jetbrains.pycharm", "https://www.jetbrains.com/pycharm", Dev, NO, 0x21D789),
    e!("PyCharm CE", "com.jetbrains.pycharm.ce", "", Dev, NO, 0x21D789),
    e!("WebStorm", "com.jetbrains.WebStorm", "https://www.jetbrains.com/webstorm", Dev, NO, 0x07C3F2),
    e!("GoLand", "com.jetbrains.goland", "https://www.jetbrains.com/go", Dev, NO, 0x0FCCCE),
    e!("CLion", "com.jetbrains.CLion", "https://www.jetbrains.com/clion", Dev, NO, 0x21D789),
    e!("RubyMine", "com.jetbrains.rubymine", "https://www.jetbrains.com/ruby", Dev, NO, 0xFE2857),
    e!("PhpStorm", "com.jetbrains.PhpStorm", "https://www.jetbrains.com/phpstorm", Dev, NO, 0xB345F1),
    e!("DataGrip", "com.jetbrains.datagrip", "https://www.jetbrains.com/datagrip", Dev, NO, 0x22D88F),
    e!("Rider", "com.jetbrains.rider", "https://www.jetbrains.com/rider", Dev, NO, 0xDD1265),
    e!("RustRover", "com.jetbrains.rustrover", "https://www.jetbrains.com/rust", Dev, NO, 0xFF6B3D),
    e!("Android Studio", "com.google.android.studio", "https://developer.android.com/studio", Dev, NO, 0x3DDC84),
    e!("iTerm2", "com.googlecode.iterm2", "https://iterm2.com", Dev, NO, 0x4ADE80),
    e!("Warp", "dev.warp.Warp-Stable", "https://www.warp.dev", Dev, NO, 0x01A4FF),
    e!("Ghostty", "com.mitchellh.ghostty", "https://ghostty.org", Dev, NO, 0x6D6DF5),
    e!("Alacritty", "org.alacritty", "https://alacritty.org", Dev, NO, 0xF5C400),
    e!("kitty", "net.kovidgoyal.kitty", "https://sw.kovidgoyal.net/kitty", Dev, NO, 0),
    e!("Hyper", "co.zeit.hyper", "https://hyper.is", Dev, NO, 0),
    e!("GitHub", "", "https://github.com", Dev, s!("https://github.com/search?q={q}", "Search GitHub…"), 0xB0B0B0),
    e!("GitHub Desktop", "com.github.GitHubClient", "https://desktop.github.com", Dev, NO, 0xB0B0B0),
    e!("GitLab", "", "https://gitlab.com", Dev, s!("https://gitlab.com/search?search={q}", "Search GitLab…"), 0xFC6D26),
    e!("Bitbucket", "", "https://bitbucket.org", Dev, NO, 0x2684FF),
    e!("Tower", "com.fournova.Tower3", "https://www.git-tower.com", Dev, NO, 0),
    e!("Fork", "com.DanPristupov.Fork", "https://git-fork.com", Dev, NO, 0),
    e!("Sourcetree", "com.torusknot.SourceTreeNotMAS", "https://www.sourcetreeapp.com", Dev, NO, 0x2684FF),
    e!("GitKraken", "com.axosoft.gitkraken", "https://www.gitkraken.com", Dev, NO, 0x179287),
    e!("Postman", "com.postmanlabs.mac", "https://www.postman.com", Dev, NO, 0xFF6C37),
    e!("Insomnia", "com.insomnia.app", "https://insomnia.rest", Dev, NO, 0x7400E1),
    e!("Docker Desktop", "com.docker.docker", "https://www.docker.com", Dev, NO, 0x2496ED),
    e!("OrbStack", "dev.kdrag0n.MacVirt", "https://orbstack.dev", Dev, NO, 0),
    e!("TablePlus", "com.tinyapp.TablePlus", "https://tableplus.com", Dev, NO, 0xFFAA33),
    e!("Sequel Ace", "com.sequel-ace.sequel-ace", "https://sequel-ace.com", Dev, NO, 0),
    e!("Proxyman", "com.proxyman.NSProxy", "https://proxyman.io", Dev, NO, 0),
    e!("Charles", "com.xk72.Charles", "https://www.charlesproxy.com", Dev, NO, 0),
    e!("Dash", "com.kapeli.dashdoc", "https://kapeli.com/dash", Dev, NO, 0),
    e!("Transmit", "com.panic.Transmit", "https://panic.com/transmit", Dev, NO, 0),
    e!("Cyberduck", "ch.sudo.cyberduck", "https://cyberduck.io", Dev, NO, 0xFFC107),
    e!("Stack Overflow", "", "https://stackoverflow.com", Dev, s!("https://stackoverflow.com/search?q={q}", "Search Stack Overflow…"), 0xF48024),
    e!("MDN Web Docs", "", "https://developer.mozilla.org", Dev, s!("https://developer.mozilla.org/en-US/search?q={q}", "Search MDN…"), 0x83D0F2),
    e!("npm", "", "https://www.npmjs.com", Dev, s!("https://www.npmjs.com/search?q={q}", "Search npm…"), 0xCB3837),
    e!("crates.io", "", "https://crates.io", Dev, s!("https://crates.io/search?q={q}", "Search crates.io…"), 0xE8943A),
    e!("PyPI", "", "https://pypi.org", Dev, s!("https://pypi.org/search/?q={q}", "Search PyPI…"), 0x3775A9),
    e!("Docker Hub", "", "https://hub.docker.com", Dev, s!("https://hub.docker.com/search?q={q}", "Search Docker Hub…"), 0x2496ED),
    e!("Vercel", "", "https://vercel.com/dashboard", Dev, NO, 0xB0B0B0),
    e!("Netlify", "", "https://app.netlify.com", Dev, NO, 0x00C7B7),
    e!("Cloudflare", "", "https://dash.cloudflare.com", Dev, NO, 0xF38020),
    e!("AWS Console", "", "https://console.aws.amazon.com", Dev, NO, 0xFF9900),
    e!("Google Cloud Console", "", "https://console.cloud.google.com", Dev, NO, 0x4285F4),
    e!("Azure Portal", "", "https://portal.azure.com", Dev, NO, 0x0078D4),
    e!("Supabase", "", "https://supabase.com/dashboard", Dev, NO, 0x3ECF8E),
    e!("Firebase", "", "https://console.firebase.google.com", Dev, NO, 0xFFCA28),
    e!("Stripe Dashboard", "", "https://dashboard.stripe.com", Dev, NO, 0x635BFF),
    e!("Sentry", "", "https://sentry.io", Dev, NO, 0x7B5EA7),
    e!("Datadog", "", "https://app.datadoghq.com", Dev, NO, 0x774AA4),
    e!("regex101", "", "https://regex101.com", Dev, NO, 0),
    e!("CodePen", "", "https://codepen.io", Dev, s!("https://codepen.io/search/pens?q={q}", "Search CodePen…"), 0),
    e!("Hugging Face Spaces", "", "https://huggingface.co/spaces", Dev, NO, 0xFFD21E),
    // ---- Design ----
    e!("Figma", "com.figma.Desktop", "https://www.figma.com", Design, NO, 0xF24E1E),
    e!("Sketch", "com.bohemiancoding.sketch3", "https://www.sketch.com", Design, NO, 0xFDAD00),
    e!("Canva", "", "https://www.canva.com", Design, NO, 0x00C4CC),
    e!("Adobe Photoshop", "com.adobe.Photoshop", "https://www.adobe.com/products/photoshop.html", Design, NO, 0x31A8FF),
    e!("Adobe Illustrator", "com.adobe.illustrator", "https://www.adobe.com/products/illustrator.html", Design, NO, 0xFF9A00),
    e!("Adobe InDesign", "com.adobe.InDesign", "https://www.adobe.com/products/indesign.html", Design, NO, 0xFF3366),
    e!("Adobe Premiere Pro", "", "https://www.adobe.com/products/premiere.html", Design, NO, 0x9999FF),
    e!("Adobe After Effects", "", "https://www.adobe.com/products/aftereffects.html", Design, NO, 0x9999FF),
    e!("Adobe Lightroom", "", "https://lightroom.adobe.com", Design, NO, 0x31A8FF),
    e!("Adobe Acrobat Reader", "com.adobe.Reader", "https://www.adobe.com/acrobat/pdf-reader.html", Design, NO, 0xFA0F00),
    e!("Adobe Creative Cloud", "com.adobe.acc.AdobeCreativeCloud", "https://creativecloud.adobe.com", Design, NO, 0xFA0F00),
    e!("Adobe Express", "", "https://new.express.adobe.com", Design, NO, 0xFF61F6),
    e!("Affinity Photo", "com.seriflabs.affinityphoto2", "https://affinity.serif.com", Design, NO, 0x7E4DD2),
    e!("Affinity Designer", "com.seriflabs.affinitydesigner2", "https://affinity.serif.com", Design, NO, 0x1B72BE),
    e!("Affinity Publisher", "com.seriflabs.affinitypublisher2", "https://affinity.serif.com", Design, NO, 0xC4295B),
    e!("Pixelmator Pro", "com.pixelmatorteam.pixelmator.x", "https://www.pixelmator.com/pro", Design, NO, 0),
    e!("Blender", "org.blenderfoundation.blender", "https://www.blender.org", Design, NO, 0xEA7600),
    e!("Krita", "org.krita", "https://krita.org", Design, NO, 0x3BABFF),
    e!("GIMP", "org.gimp.gimp-2.10", "https://www.gimp.org", Design, NO, 0),
    e!("Inkscape", "org.inkscape.Inkscape", "https://inkscape.org", Design, NO, 0),
    e!("Penpot", "", "https://design.penpot.app", Design, NO, 0x31EFB8),
    e!("Framer", "", "https://framer.com", Design, NO, 0x0099FF),
    e!("Spline", "", "https://spline.design", Design, NO, 0),
    e!("Rive", "", "https://rive.app", Design, NO, 0),
    e!("Unsplash", "", "https://unsplash.com", Design, s!("https://unsplash.com/s/photos/{q}", "Search Unsplash…"), 0xB0B0B0),
    e!("Pexels", "", "https://www.pexels.com", Design, s!("https://www.pexels.com/search/{q}/", "Search Pexels…"), 0x05A081),
    e!("Coolors", "", "https://coolors.co", Design, NO, 0x0066FF),
    e!("Font Book", "com.apple.FontBook", "", Design, NO, 0x8E8E93),
    e!("Preview", "com.apple.Preview", "", Design, NO, 0x5AC8FA),
    e!("Digital Color Meter", "com.apple.DigitalColorMeter", "", Design, NO, 0),
    e!("ColorSync Utility", "com.apple.ColorSyncUtility", "", Design, NO, 0),
    // ---- Browsers ----
    e!("Safari", "com.apple.Safari", "", Browser, s!("https://www.google.com/search?q={q}", "Search the web…"), 0x0A84FF),
    e!("Google Chrome", "com.google.Chrome", "https://www.google.com/chrome", Browser, s!("https://www.google.com/search?q={q}", "Search Google…"), 0x4285F4),
    e!("Firefox", "org.mozilla.firefox", "https://www.mozilla.org/firefox", Browser, NO, 0xFF7139),
    e!("Arc", "company.thebrowser.Browser", "https://arc.net", Browser, NO, 0xFF5C8A),
    e!("Brave", "com.brave.Browser", "https://brave.com", Browser, NO, 0xFB542B),
    e!("Microsoft Edge", "com.microsoft.edgemac", "https://www.microsoft.com/edge", Browser, NO, 0x0E9AD5),
    e!("Opera", "com.operasoftware.Opera", "https://www.opera.com", Browser, NO, 0xFF1B2D),
    e!("Vivaldi", "com.vivaldi.Vivaldi", "https://vivaldi.com", Browser, NO, 0xEF3939),
    e!("Tor Browser", "org.torproject.torbrowser", "https://www.torproject.org", Browser, NO, 0x7D4698),
    e!("Orion", "com.kagi.kagimacOS", "https://kagi.com/orion", Browser, NO, 0xFFB319),
    e!("DuckDuckGo Browser", "com.duckduckgo.macos.browser", "https://duckduckgo.com", Browser, s!("https://duckduckgo.com/?q={q}", "Search DuckDuckGo…"), 0xDE5833),
    e!("Chromium", "org.chromium.Chromium", "https://www.chromium.org", Browser, NO, 0x4285F4),
    e!("Chrome Canary", "com.google.Chrome.canary", "", Browser, NO, 0xF4B400),
    e!("Firefox Developer Edition", "org.mozilla.firefoxdeveloperedition", "", Browser, NO, 0x0A84FF),
    e!("Safari Technology Preview", "com.apple.SafariTechnologyPreview", "", Browser, NO, 0xFF9F0A),
    e!("Google", "", "https://www.google.com", Browser, s!("https://www.google.com/search?q={q}", "Search Google…"), 0x4285F4),
    e!("Bing", "", "https://www.bing.com", Browser, s!("https://www.bing.com/search?q={q}", "Search Bing…"), 0x0C8484),
    e!("DuckDuckGo", "", "https://duckduckgo.com", Browser, s!("https://duckduckgo.com/?q={q}", "Search DuckDuckGo…"), 0xDE5833),
    e!("Brave Search", "", "https://search.brave.com", Browser, s!("https://search.brave.com/search?q={q}", "Search Brave…"), 0xFB542B),
    e!("Ecosia", "", "https://www.ecosia.org", Browser, s!("https://www.ecosia.org/search?q={q}", "Search Ecosia…"), 0x36ACB9),
    e!("Google Images", "", "https://images.google.com", Browser, s!("https://www.google.com/search?tbm=isch&q={q}", "Search images…"), 0x4285F4),
    e!("Google Scholar", "", "https://scholar.google.com", Browser, s!("https://scholar.google.com/scholar?q={q}", "Search Google Scholar…"), 0x4285F4),
    e!("Wikipedia", "", "https://www.wikipedia.org", Browser, s!("https://en.wikipedia.org/w/index.php?search={q}", "Search Wikipedia…"), 0xB0B0B0),
    e!("Wolfram Alpha", "", "https://www.wolframalpha.com", Browser, s!("https://www.wolframalpha.com/input?i={q}", "Ask Wolfram Alpha…"), 0xFF6600),
    e!("Internet Archive", "", "https://archive.org", Browser, s!("https://archive.org/search?query={q}", "Search the Internet Archive…"), 0),
    // ---- Finance ----
    e!("PayPal", "", "https://www.paypal.com", Fin, NO, 0x003087),
    e!("Venmo", "", "https://venmo.com", Fin, NO, 0x3D95CE),
    e!("Cash App", "", "https://cash.app", Fin, NO, 0x00D632),
    e!("Wise", "", "https://wise.com", Fin, NO, 0x9FE870),
    e!("Revolut", "", "https://www.revolut.com", Fin, NO, 0x0666EB),
    e!("Monzo", "", "https://monzo.com", Fin, NO, 0xFF4F40),
    e!("Robinhood", "", "https://robinhood.com", Fin, NO, 0x00C805),
    e!("Coinbase", "", "https://www.coinbase.com", Fin, NO, 0x0052FF),
    e!("Binance", "", "https://www.binance.com", Fin, NO, 0xF0B90B),
    e!("Fidelity", "", "https://www.fidelity.com", Fin, NO, 0x368727),
    e!("Charles Schwab", "", "https://www.schwab.com", Fin, NO, 0x00A0DF),
    e!("Vanguard", "", "https://investor.vanguard.com", Fin, NO, 0x96151D),
    e!("Chase", "", "https://www.chase.com", Fin, NO, 0x117ACA),
    e!("Bank of America", "", "https://www.bankofamerica.com", Fin, NO, 0xE31837),
    e!("Wells Fargo", "", "https://www.wellsfargo.com", Fin, NO, 0xD71E28),
    e!("American Express", "", "https://www.americanexpress.com", Fin, NO, 0x006FCF),
    e!("YNAB", "", "https://app.ynab.com", Fin, NO, 0x85C4E9),
    e!("Monarch Money", "", "https://app.monarchmoney.com", Fin, NO, 0xFF7A45),
    e!("QuickBooks", "", "https://quickbooks.intuit.com", Fin, NO, 0x2CA01C),
    e!("Xero", "", "https://go.xero.com", Fin, NO, 0x13B5EA),
    e!("FreshBooks", "", "https://my.freshbooks.com", Fin, NO, 0x0075DD),
    e!("TradingView", "", "https://www.tradingview.com", Fin, s!("https://www.tradingview.com/symbols/{q}/", "Open a ticker on TradingView…"), 0x2962FF),
    e!("Yahoo Finance", "", "https://finance.yahoo.com", Fin, s!("https://finance.yahoo.com/quote/{q}", "Open a ticker on Yahoo Finance…"), 0x6001D2),
    e!("Google Finance", "", "https://www.google.com/finance", Fin, NO, 0x4285F4),
    e!("Splitwise", "", "https://secure.splitwise.com", Fin, NO, 0x5BC5A7),
    e!("Stocks", "com.apple.stocks", "", Fin, NO, 0x8E8E93),
    // ---- Utilities ----
    e!("Calculator", "com.apple.calculator", "", Util, NO, 0xFF9F0A),
    e!("Weather", "com.apple.weather", "", Util, NO, 0x4FA3FF),
    e!("Clock", "com.apple.clock", "", Util, NO, 0x8E8E93),
    e!("Dictionary", "com.apple.Dictionary", "", Util, NO, 0x8E8E93),
    e!("Maps", "com.apple.Maps", "", Util, s!("maps://?q={q}", "Search Maps…"), 0x34C759),
    e!("Home", "com.apple.Home", "", Util, NO, 0xFF9F0A),
    e!("Find My", "com.apple.findmy", "", Util, NO, 0x34C759),
    e!("Passwords", "com.apple.Passwords", "", Util, NO, 0x8E8E93),
    e!("Archive Utility", "com.apple.archiveutility", "", Util, NO, 0),
    e!("The Unarchiver", "cx.c3.theunarchiver", "https://theunarchiver.com", Util, NO, 0),
    e!("Keka", "com.aone.keka", "https://www.keka.io", Util, NO, 0),
    e!("BetterZip", "com.macitbetter.betterzip", "https://macitbetter.com", Util, NO, 0),
    e!("1Password", "com.1password.1password", "https://1password.com", Util, NO, 0x1A8CFF),
    e!("Bitwarden", "com.bitwarden.desktop", "https://vault.bitwarden.com", Util, NO, 0x175DDC),
    e!("KeePassXC", "org.keepassxc.keepassxc", "https://keepassxc.org", Util, NO, 0x6CAC4D),
    e!("Dashlane", "com.dashlane.dashlanephonefinal", "https://www.dashlane.com", Util, NO, 0),
    e!("LastPass", "", "https://lastpass.com", Util, NO, 0xD32D27),
    e!("Rectangle", "com.knollsoft.Rectangle", "https://rectangleapp.com", Util, NO, 0),
    e!("Magnet", "com.crowdcafe.windowmagnet", "https://magnet.crowdcafe.com", Util, NO, 0),
    e!("Moom", "com.manytricks.Moom", "https://manytricks.com/moom", Util, NO, 0),
    e!("Bartender", "com.surteesstudios.Bartender", "https://www.macbartender.com", Util, NO, 0),
    e!("BetterTouchTool", "com.hegenberg.BetterTouchTool", "https://folivora.ai", Util, NO, 0),
    e!("Keyboard Maestro", "com.stairways.keyboardmaestro.editor", "https://www.keyboardmaestro.com", Util, NO, 0),
    e!("Karabiner-Elements", "org.pqrs.Karabiner-Elements.Settings", "https://karabiner-elements.pqrs.org", Util, NO, 0),
    e!("Hammerspoon", "org.hammerspoon.Hammerspoon", "https://www.hammerspoon.org", Util, NO, 0),
    e!("CleanShot X", "pl.maketheweb.cleanshotx", "https://cleanshot.com", Util, NO, 0),
    e!("Shottr", "cc.ffitch.shottr", "https://shottr.cc", Util, NO, 0),
    e!("Maccy", "org.p0deje.Maccy", "https://maccy.app", Util, NO, 0),
    e!("Paste", "com.wiheads.paste", "https://pasteapp.io", Util, NO, 0),
    e!("AltTab", "com.lwouis.alt-tab-macos", "https://alt-tab-macos.netlify.app", Util, NO, 0),
    e!("Stats", "eu.exelban.Stats", "https://github.com/exelban/stats", Util, NO, 0),
    e!("iStat Menus", "com.bjango.istatmenus", "https://bjango.com/mac/istatmenus", Util, NO, 0),
    e!("AppCleaner", "net.freemacsoft.AppCleaner", "https://freemacsoft.net/appcleaner", Util, NO, 0),
    e!("CleanMyMac", "", "https://macpaw.com/cleanmymac", Util, NO, 0),
    e!("Amphetamine", "com.if.Amphetamine", "", Util, NO, 0),
    e!("Transmission", "org.m0k.transmission", "https://transmissionbt.com", Util, NO, 0),
    e!("qBittorrent", "org.qbittorrent.qBittorrent", "https://www.qbittorrent.org", Util, NO, 0x3E8FD1),
    e!("Carbon Copy Cloner", "com.bombich.ccc", "https://bombich.com", Util, NO, 0),
    e!("Google Drive Desktop", "", "https://www.google.com/drive/download", Util, NO, 0x1FA463),
    e!("NordVPN", "com.nordvpn.macos", "https://nordvpn.com", Util, NO, 0x4687FF),
    e!("ExpressVPN", "com.expressvpn.ExpressVPN", "https://www.expressvpn.com", Util, NO, 0xDA3940),
    e!("Mullvad VPN", "net.mullvad.vpn", "https://mullvad.net", Util, NO, 0x44AD4D),
    e!("Proton VPN", "ch.protonvpn.mac", "https://protonvpn.com", Util, NO, 0x6D4AFF),
    e!("Tailscale", "io.tailscale.ipn.macos", "https://login.tailscale.com", Util, NO, 0),
    e!("WireGuard", "com.wireguard.macos", "https://www.wireguard.com", Util, NO, 0x88171A),
    e!("Little Snitch", "at.obdev.LittleSnitchConfiguration", "https://www.obdev.at/littlesnitch", Util, NO, 0),
    e!("LuLu", "com.objective-see.lulu.app", "https://objective-see.org/products/lulu.html", Util, NO, 0),
    e!("Parallels Desktop", "com.parallels.desktop.console", "https://www.parallels.com", Util, NO, 0xEF3B3B),
    e!("VMware Fusion", "com.vmware.fusion", "https://www.vmware.com/products/fusion.html", Util, NO, 0),
    e!("UTM", "com.utmapp.UTM", "https://mac.getutm.app", Util, NO, 0),
    e!("VirtualBox", "org.virtualbox.app.VirtualBoxVM", "https://www.virtualbox.org", Util, NO, 0),
    e!("Microsoft Remote Desktop", "com.microsoft.rdc.macos", "", Util, NO, 0),
    e!("Backblaze", "", "https://secure.backblaze.com", Util, NO, 0xE21E2E),
    e!("Speedtest", "", "https://www.speedtest.net", Util, NO, 0x141526),
    e!("Have I Been Pwned", "", "https://haveibeenpwned.com", Util, NO, 0),
    e!("WhatsMyIP", "", "https://www.whatismyip.com", Util, NO, 0),
    // ---- System ----
    e!("Finder", "com.apple.finder", "", Sys, NO, 0x0A84FF),
    e!("System Settings", "com.apple.systempreferences", "", Sys, NO, 0x8E8E93),
    e!("App Store", "com.apple.AppStore", "", Sys, s!("macappstore://search.itunes.apple.com/WebObjects/MZSearch.woa/wa/search?q={q}", "Search the App Store…"), 0x0A84FF),
    e!("Activity Monitor", "com.apple.ActivityMonitor", "", Sys, NO, 0x8E8E93),
    e!("Disk Utility", "com.apple.DiskUtility", "", Sys, NO, 0x8E8E93),
    e!("Console", "com.apple.Console", "", Sys, NO, 0x8E8E93),
    e!("Keychain Access", "com.apple.keychainaccess", "", Sys, NO, 0x8E8E93),
    e!("Screenshot", "com.apple.Screenshot", "", Sys, NO, 0x8E8E93),
    e!("Script Editor", "com.apple.ScriptEditor2", "", Sys, NO, 0x8E8E93),
    e!("Automator", "com.apple.Automator", "", Sys, NO, 0x8E8E93),
    e!("System Information", "com.apple.SystemProfiler", "", Sys, NO, 0x8E8E93),
    e!("Image Capture", "com.apple.Image_Capture", "", Sys, NO, 0x8E8E93),
    e!("Migration Assistant", "com.apple.MigrationAssistant", "", Sys, NO, 0x8E8E93),
    e!("Directory Utility", "com.apple.DirectoryUtility", "", Sys, NO, 0x8E8E93),
    e!("VoiceOver Utility", "com.apple.VoiceOverUtility", "", Sys, NO, 0x8E8E93),
    e!("Bluetooth File Exchange", "com.apple.BluetoothFileExchange", "", Sys, NO, 0x0A84FF),
    e!("Photo Booth", "com.apple.PhotoBooth", "", Sys, NO, 0xFF453A),
    e!("Apple Configurator", "com.apple.configurator.ui", "", Sys, NO, 0x8E8E93),
    e!("Mission Control", "com.apple.exposelauncher", "", Sys, NO, 0x8E8E93),
    e!("Grapher", "com.apple.grapher", "", Sys, NO, 0x8E8E93),
    e!("Chess", "com.apple.Chess", "", Games, NO, 0x8E8E93),
    // ---- Games ----
    e!("Steam", "com.valvesoftware.steam", "https://store.steampowered.com", Games, s!("https://store.steampowered.com/search/?term={q}", "Search Steam…"), 0x66C0F4),
    e!("Epic Games Launcher", "com.epicgames.EpicGamesLauncher", "https://store.epicgames.com", Games, s!("https://store.epicgames.com/browse?q={q}", "Search Epic Games…"), 0xB0B0B0),
    e!("Battle.net", "", "https://www.blizzard.com", Games, NO, 0x00AEFF),
    e!("GOG Galaxy", "", "https://www.gog.com", Games, s!("https://www.gog.com/games?query={q}", "Search GOG…"), 0x9B59B6),
    e!("Roblox", "com.roblox.RobloxPlayer", "https://www.roblox.com", Games, NO, 0xE2231A),
    e!("Minecraft", "", "https://www.minecraft.net", Games, NO, 0x62B47A),
    e!("CrossOver", "com.codeweavers.CrossOver", "https://www.codeweavers.com", Games, NO, 0),
    e!("OpenEmu", "org.openemu.OpenEmu", "https://openemu.org", Games, NO, 0),
    e!("itch.io", "", "https://itch.io", Games, s!("https://itch.io/search?q={q}", "Search itch.io…"), 0xFA5C5C),
    e!("Chess.com", "", "https://www.chess.com", Games, NO, 0x81B64C),
    e!("Lichess", "", "https://lichess.org", Games, NO, 0),
    e!("Wordle", "", "https://www.nytimes.com/games/wordle", Games, NO, 0x6AAA64),
    e!("NYT Games", "", "https://www.nytimes.com/crosswords", Games, NO, 0),
    e!("Xbox Cloud Gaming", "", "https://www.xbox.com/play", Games, NO, 0x107C10),
    e!("GeForce NOW", "", "https://play.geforcenow.com", Games, NO, 0x76B900),
    e!("Nintendo", "", "https://www.nintendo.com", Games, NO, 0xE60012),
    e!("PlayStation", "", "https://www.playstation.com", Games, NO, 0x0070D1),
    e!("Xbox", "", "https://www.xbox.com", Games, NO, 0x107C10),
    e!("IGN", "", "https://www.ign.com", Games, s!("https://www.ign.com/search?q={q}", "Search IGN…"), 0xBF1313),
    // ---- Shopping ----
    e!("Amazon", "", "https://www.amazon.com", Shop, s!("https://www.amazon.com/s?k={q}", "Search Amazon…"), 0xFF9900),
    e!("eBay", "", "https://www.ebay.com", Shop, s!("https://www.ebay.com/sch/i.html?_nkw={q}", "Search eBay…"), 0xE53238),
    e!("Etsy", "", "https://www.etsy.com", Shop, s!("https://www.etsy.com/search?q={q}", "Search Etsy…"), 0xF1641E),
    e!("Walmart", "", "https://www.walmart.com", Shop, s!("https://www.walmart.com/search?q={q}", "Search Walmart…"), 0x0071CE),
    e!("Target", "", "https://www.target.com", Shop, s!("https://www.target.com/s?searchTerm={q}", "Search Target…"), 0xCC0000),
    e!("Best Buy", "", "https://www.bestbuy.com", Shop, s!("https://www.bestbuy.com/site/searchpage.jsp?st={q}", "Search Best Buy…"), 0x0046BE),
    e!("Costco", "", "https://www.costco.com", Shop, s!("https://www.costco.com/CatalogSearch?keyword={q}", "Search Costco…"), 0xE31837),
    e!("Home Depot", "", "https://www.homedepot.com", Shop, s!("https://www.homedepot.com/s/{q}", "Search Home Depot…"), 0xF96302),
    e!("IKEA", "", "https://www.ikea.com", Shop, s!("https://www.ikea.com/us/en/search/?q={q}", "Search IKEA…"), 0x0058A3),
    e!("AliExpress", "", "https://www.aliexpress.com", Shop, s!("https://www.aliexpress.com/wholesale?SearchText={q}", "Search AliExpress…"), 0xFF4747),
    e!("Temu", "", "https://www.temu.com", Shop, NO, 0xFB7701),
    e!("Shein", "", "https://www.shein.com", Shop, NO, 0),
    e!("Wayfair", "", "https://www.wayfair.com", Shop, s!("https://www.wayfair.com/keyword.php?keyword={q}", "Search Wayfair…"), 0x7B189F),
    e!("Newegg", "", "https://www.newegg.com", Shop, s!("https://www.newegg.com/p/pl?d={q}", "Search Newegg…"), 0xF7941D),
    e!("B&H Photo", "", "https://www.bhphotovideo.com", Shop, s!("https://www.bhphotovideo.com/c/search?q={q}", "Search B&H…"), 0),
    e!("Apple Store", "", "https://www.apple.com/shop", Shop, NO, 0x8E8E93),
    e!("Shopify", "", "https://admin.shopify.com", Shop, NO, 0x95BF47),
    e!("Instacart", "", "https://www.instacart.com", Shop, s!("https://www.instacart.com/store/s?k={q}", "Search Instacart…"), 0x43B02A),
    e!("DoorDash", "", "https://www.doordash.com", Shop, s!("https://www.doordash.com/search/store/{q}/", "Search DoorDash…"), 0xFF3008),
    e!("Uber Eats", "", "https://www.ubereats.com", Shop, NO, 0x06C167),
    e!("Grubhub", "", "https://www.grubhub.com", Shop, NO, 0xF63440),
    e!("Deliveroo", "", "https://deliveroo.co.uk", Shop, NO, 0x00CCBC),
    e!("Just Eat", "", "https://www.just-eat.co.uk", Shop, NO, 0xF36D00),
    e!("Vinted", "", "https://www.vinted.com", Shop, NO, 0x09B1BA),
    e!("Depop", "", "https://www.depop.com", Shop, NO, 0xFF2300),
    e!("StockX", "", "https://stockx.com", Shop, s!("https://stockx.com/search?s={q}", "Search StockX…"), 0x08A05C),
    e!("Nike", "", "https://www.nike.com", Shop, s!("https://www.nike.com/w?q={q}", "Search Nike…"), 0),
    e!("Zalando", "", "https://www.zalando.com", Shop, NO, 0xFF6900),
    e!("Craigslist", "", "https://www.craigslist.org", Shop, NO, 0x7B1FA2),
    e!("Facebook Marketplace", "", "https://www.facebook.com/marketplace", Shop, s!("https://www.facebook.com/marketplace/search?query={q}", "Search Marketplace…"), 0x1877F2),
    e!("Google Shopping", "", "https://shopping.google.com", Shop, s!("https://www.google.com/search?tbm=shop&q={q}", "Search Google Shopping…"), 0x4285F4),
    e!("Kroger", "", "https://www.kroger.com", Shop, NO, 0x0B5FA5),
    e!("Tesco", "", "https://www.tesco.com", Shop, NO, 0x00539F),
    // ---- Travel ----
    e!("Google Maps", "", "https://maps.google.com", Travel, s!("https://www.google.com/maps/search/?api=1&query={q}", "Search Google Maps…"), 0x34A853),
    e!("Waze", "", "https://www.waze.com/live-map", Travel, NO, 0x33CCFF),
    e!("Uber", "", "https://m.uber.com", Travel, NO, 0xB0B0B0),
    e!("Lyft", "", "https://www.lyft.com", Travel, NO, 0xFF00BF),
    e!("Airbnb", "", "https://www.airbnb.com", Travel, s!("https://www.airbnb.com/s/{q}/homes", "Search Airbnb…"), 0xFF5A5F),
    e!("Booking.com", "", "https://www.booking.com", Travel, s!("https://www.booking.com/searchresults.html?ss={q}", "Search Booking.com…"), 0x003B95),
    e!("Expedia", "", "https://www.expedia.com", Travel, NO, 0xFFCC00),
    e!("Tripadvisor", "", "https://www.tripadvisor.com", Travel, s!("https://www.tripadvisor.com/Search?q={q}", "Search Tripadvisor…"), 0x34E0A1),
    e!("Skyscanner", "", "https://www.skyscanner.net", Travel, NO, 0x0770E3),
    e!("Kayak", "", "https://www.kayak.com", Travel, NO, 0xFF690F),
    e!("Google Flights", "", "https://www.google.com/travel/flights", Travel, NO, 0x4285F4),
    e!("Hopper", "", "https://www.hopper.com", Travel, NO, 0xFF5A5F),
    e!("Hotels.com", "", "https://www.hotels.com", Travel, NO, 0xD32F2F),
    e!("Trivago", "", "https://www.trivago.com", Travel, NO, 0xE32851),
    e!("Vrbo", "", "https://www.vrbo.com", Travel, NO, 0x245ABC),
    e!("Hostelworld", "", "https://www.hostelworld.com", Travel, NO, 0xF26B21),
    e!("Citymapper", "", "https://citymapper.com", Travel, NO, 0x33C569),
    e!("Transit", "", "https://transitapp.com", Travel, NO, 0x1AB759),
    e!("Rome2Rio", "", "https://www.rome2rio.com", Travel, NO, 0),
    e!("Trainline", "", "https://www.thetrainline.com", Travel, NO, 0x00C08B),
    e!("Amtrak", "", "https://www.amtrak.com", Travel, NO, 0),
    e!("Eurostar", "", "https://www.eurostar.com", Travel, NO, 0),
    e!("Delta", "", "https://www.delta.com", Travel, NO, 0xC01933),
    e!("United", "", "https://www.united.com", Travel, NO, 0x0033A0),
    e!("American Airlines", "", "https://www.aa.com", Travel, NO, 0x0078D2),
    e!("Southwest", "", "https://www.southwest.com", Travel, NO, 0x304CB2),
    e!("Ryanair", "", "https://www.ryanair.com", Travel, NO, 0x073590),
    e!("easyJet", "", "https://www.easyjet.com", Travel, NO, 0xFF6600),
    e!("British Airways", "", "https://www.britishairways.com", Travel, NO, 0x075AAA),
    e!("Lufthansa", "", "https://www.lufthansa.com", Travel, NO, 0x05164D),
    e!("Emirates", "", "https://www.emirates.com", Travel, NO, 0xD71921),
    e!("FlightAware", "", "https://www.flightaware.com", Travel, s!("https://www.flightaware.com/live/flight/{q}", "Track a flight…"), 0x0A4D8C),
    e!("Flightradar24", "", "https://www.flightradar24.com", Travel, s!("https://www.flightradar24.com/data/flights/{q}", "Track a flight…"), 0xFFB100),
    e!("Google Earth", "", "https://earth.google.com/web", Travel, NO, 0x4285F4),
    e!("Google Earth Pro", "com.google.GoogleEarthPro", "", Travel, NO, 0x4285F4),
    e!("AllTrails", "", "https://www.alltrails.com", Travel, s!("https://www.alltrails.com/search?q={q}", "Search AllTrails…"), 0x428A13),
    e!("Komoot", "", "https://www.komoot.com", Travel, NO, 0x6AA127),
    e!("OpenTable", "", "https://www.opentable.com", Travel, NO, 0xDA3743),
    e!("Resy", "", "https://resy.com", Travel, NO, 0),
    e!("TheFork", "", "https://www.thefork.com", Travel, NO, 0x00665F),
    // ---- News & Reading ----
    e!("Books", "com.apple.iBooksX", "", News, NO, 0xFF9F0A),
    e!("Kindle", "", "https://read.amazon.com", News, NO, 0xFF9900),
    e!("Apple News", "", "https://www.apple.com/apple-news", News, NO, 0xFF3B30),
    e!("Google News", "", "https://news.google.com", News, s!("https://news.google.com/search?q={q}", "Search Google News…"), 0x4285F4),
    e!("BBC News", "", "https://www.bbc.com/news", News, s!("https://www.bbc.co.uk/search?q={q}", "Search BBC…"), 0xBB1919),
    e!("CNN", "", "https://www.cnn.com", News, s!("https://www.cnn.com/search?q={q}", "Search CNN…"), 0xCC0000),
    e!("The New York Times", "", "https://www.nytimes.com", News, s!("https://www.nytimes.com/search?query={q}", "Search the NYT…"), 0xB0B0B0),
    e!("The Guardian", "", "https://www.theguardian.com", News, s!("https://www.theguardian.com/search?q={q}", "Search the Guardian…"), 0x052962),
    e!("Washington Post", "", "https://www.washingtonpost.com", News, NO, 0),
    e!("Wall Street Journal", "", "https://www.wsj.com", News, NO, 0),
    e!("Bloomberg", "", "https://www.bloomberg.com", News, s!("https://www.bloomberg.com/search?query={q}", "Search Bloomberg…"), 0x5200FF),
    e!("Reuters", "", "https://www.reuters.com", News, s!("https://www.reuters.com/site-search/?query={q}", "Search Reuters…"), 0xFF8000),
    e!("The Verge", "", "https://www.theverge.com", News, s!("https://www.theverge.com/search?q={q}", "Search The Verge…"), 0xFA4B60),
    e!("TechCrunch", "", "https://techcrunch.com", News, s!("https://techcrunch.com/search/{q}", "Search TechCrunch…"), 0x0A9E01),
    e!("Ars Technica", "", "https://arstechnica.com", News, s!("https://arstechnica.com/search/?q={q}", "Search Ars Technica…"), 0xFF4E00),
    e!("Wired", "", "https://www.wired.com", News, s!("https://www.wired.com/search/?q={q}", "Search Wired…"), 0),
    e!("The Economist", "", "https://www.economist.com", News, NO, 0xE3120B),
    e!("Feedly", "", "https://feedly.com", News, NO, 0x2BB24C),
    e!("Inoreader", "", "https://www.inoreader.com", News, NO, 0x1875F0),
    e!("NetNewsWire", "com.ranchero.NetNewsWire-Evergreen", "https://netnewswire.com", News, NO, 0x2F80ED),
    e!("Reeder", "", "https://reederapp.com", News, NO, 0),
    e!("Pocket", "", "https://getpocket.com", News, NO, 0xEF4056),
    e!("Instapaper", "", "https://www.instapaper.com", News, NO, 0),
    e!("Readwise", "", "https://readwise.io", News, NO, 0),
    e!("Apple Books Store", "", "https://books.apple.com", News, NO, 0xFF9F0A),
    e!("Project Gutenberg", "", "https://www.gutenberg.org", News, s!("https://www.gutenberg.org/ebooks/search/?query={q}", "Search Project Gutenberg…"), 0),
    e!("arXiv", "", "https://arxiv.org", News, s!("https://arxiv.org/search/?query={q}", "Search arXiv…"), 0xB31B1B),
    e!("Dictionary.com", "", "https://www.dictionary.com", News, s!("https://www.dictionary.com/browse/{q}", "Look up a word…"), 0x0F52BA),
    e!("Merriam-Webster", "", "https://www.merriam-webster.com", News, s!("https://www.merriam-webster.com/dictionary/{q}", "Look up a word…"), 0x1D4E89),
    e!("Thesaurus", "", "https://www.thesaurus.com", News, s!("https://www.thesaurus.com/browse/{q}", "Find a synonym…"), 0),
    // ---- Education ----
    e!("Khan Academy", "", "https://www.khanacademy.org", Edu, s!("https://www.khanacademy.org/search?page_search_query={q}", "Search Khan Academy…"), 0x14BF96),
    e!("Coursera", "", "https://www.coursera.org", Edu, s!("https://www.coursera.org/search?query={q}", "Search Coursera…"), 0x0056D2),
    e!("edX", "", "https://www.edx.org", Edu, s!("https://www.edx.org/search?q={q}", "Search edX…"), 0x02262B),
    e!("Udemy", "", "https://www.udemy.com", Edu, s!("https://www.udemy.com/courses/search/?q={q}", "Search Udemy…"), 0xA435F0),
    e!("Duolingo", "", "https://www.duolingo.com", Edu, NO, 0x58CC02),
    e!("Anki", "net.ankiweb.dtop", "https://apps.ankiweb.net", Edu, NO, 0x3B82F6),
    e!("Quizlet", "", "https://quizlet.com", Edu, s!("https://quizlet.com/search?query={q}", "Search Quizlet…"), 0x4255FF),
    e!("Brilliant", "", "https://brilliant.org", Edu, NO, 0x57B83C),
    e!("Codecademy", "", "https://www.codecademy.com", Edu, s!("https://www.codecademy.com/search?query={q}", "Search Codecademy…"), 0),
    e!("freeCodeCamp", "", "https://www.freecodecamp.org", Edu, NO, 0),
    e!("LeetCode", "", "https://leetcode.com", Edu, s!("https://leetcode.com/problemset/?search={q}", "Search LeetCode…"), 0xFFA116),
    e!("MIT OpenCourseWare", "", "https://ocw.mit.edu", Edu, s!("https://ocw.mit.edu/search/?q={q}", "Search MIT OCW…"), 0xA31F34),
    e!("Wikipedia (Simple)", "", "https://simple.wikipedia.org", Edu, s!("https://simple.wikipedia.org/w/index.php?search={q}", "Search Simple Wikipedia…"), 0),
    e!("Google Classroom", "", "https://classroom.google.com", Edu, NO, 0x0F9D58),
    e!("Canvas", "", "https://www.instructure.com/canvas", Edu, NO, 0xE72429),
    e!("Moodle", "", "https://moodle.org", Edu, NO, 0xF98012),
    e!("Wolfram Cloud", "", "https://www.wolframcloud.com", Edu, NO, 0),
    e!("Desmos", "", "https://www.desmos.com/calculator", Edu, NO, 0x2C8B54),
    e!("GeoGebra", "", "https://www.geogebra.org", Edu, NO, 0),
    e!("Skillshare", "", "https://www.skillshare.com", Edu, NO, 0x00FF84),
    e!("MasterClass", "", "https://www.masterclass.com", Edu, NO, 0),
    e!("Babbel", "", "https://www.babbel.com", Edu, NO, 0xFF8A00),
    e!("Memrise", "", "https://www.memrise.com", Edu, NO, 0),
    // ---- Health ----
    e!("MyFitnessPal", "", "https://www.myfitnesspal.com", Health, NO, 0x0066EE),
    e!("Calm", "", "https://www.calm.com", Health, NO, 0x4E8EF7),
    e!("Headspace", "", "https://www.headspace.com", Health, NO, 0xF47D31),
    e!("Peloton", "", "https://www.onepeloton.com", Health, NO, 0xDF1C2F),
    e!("Fitbit", "", "https://www.fitbit.com", Health, NO, 0x00B0B9),
    e!("Garmin Connect", "", "https://connect.garmin.com", Health, NO, 0x007CC3),
    e!("WHOOP", "", "https://www.whoop.com", Health, NO, 0),
    e!("Oura", "", "https://ouraring.com", Health, NO, 0),
    e!("Zwift", "", "https://www.zwift.com", Health, NO, 0xFC6719),
    e!("Cronometer", "", "https://cronometer.com", Health, NO, 0xF5A623),
    e!("Noom", "", "https://www.noom.com", Health, NO, 0),
    e!("Flo", "", "https://flo.health", Health, NO, 0xFF5A8A),
    e!("WebMD", "", "https://www.webmd.com", Health, s!("https://www.webmd.com/search/search_results/default.aspx?query={q}", "Search WebMD…"), 0x0066CC),
    e!("Mayo Clinic", "", "https://www.mayoclinic.org", Health, s!("https://www.mayoclinic.org/search/search-results?q={q}", "Search Mayo Clinic…"), 0x0057B8),
    e!("NHS", "", "https://www.nhs.uk", Health, s!("https://www.nhs.uk/search/results?q={q}", "Search the NHS…"), 0x005EB8),
    e!("Sleep Cycle", "", "https://www.sleepcycle.com", Health, NO, 0),
    e!("Insight Timer", "", "https://insighttimer.com", Health, NO, 0),
    e!("Strong", "", "https://www.strong.app", Health, NO, 0),
    e!("Yazio", "", "https://www.yazio.com", Health, NO, 0),
    e!("Health", "", "https://www.apple.com/ios/health", Health, NO, 0xFF2D55),
    e!("Doximity", "", "https://www.doximity.com", Health, NO, 0),
    e!("ZocDoc", "", "https://www.zocdoc.com", Health, NO, 0xFFC700),
    e!("GoodRx", "", "https://www.goodrx.com", Health, s!("https://www.goodrx.com/{q}", "Look up a medication…"), 0xFFDD00),
];

// ---------------------------------------------------------------------------
// Installed apps
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Installed { pub name: String, pub bundle: String, pub path: String, pub category: String }

pub fn scan_dirs() -> Vec<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    vec!["/Applications".into(), "/Applications/Utilities".into(), "/System/Applications".into(), "/System/Applications/Utilities".into(),
         format!("{home}/Applications"), "/System/Library/CoreServices/Applications".into()]
}

/// Modification times of the scanned folders, to know whether a rescan is needed.
pub fn dir_stamps() -> Vec<Option<std::time::SystemTime>> {
    scan_dirs().iter().map(|d| std::fs::metadata(d).and_then(|m| m.modified()).ok()).collect()
}

fn read_app(path: &str) -> Option<Installed> {
    autoreleasepool(|_| unsafe {
        let b = NSBundle::bundleWithPath(&NSString::from_str(path))?;
        let bundle = b.bundleIdentifier()?.to_string();
        let get = |k: &str| -> Option<Retained<AnyObject>> { b.objectForInfoDictionaryKey(&NSString::from_str(k)) };
        let text = |k: &str| get(k).and_then(|o| o.downcast::<NSString>().ok()).map(|s| s.to_string()).filter(|s| !s.trim().is_empty());
        if let Some(o) = get("LSBackgroundOnly") { let v: bool = msg_send![&*o, boolValue]; if v { return None; } }
        let stem = Path::new(path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let name = text("CFBundleDisplayName").or_else(|| text("CFBundleName")).unwrap_or(stem);
        Some(Installed { name, bundle, path: path.to_string(), category: text("LSApplicationCategoryType").unwrap_or_default() })
    })
}

use objc2::rc::Retained;

fn apps_in(dir: &str, depth: u32, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') { continue; }
        let p = e.path();
        if name.ends_with(".app") { out.push(p.to_string_lossy().to_string()); }
        else if depth > 0 && p.is_dir() { apps_in(&p.to_string_lossy(), depth - 1, out); }
    }
}

/// Every app on this Mac: the standard folders (one level of subfolders) plus Spotlight. Slow; run it off the main thread.
pub fn scan_installed() -> Vec<Installed> {
    let mut paths: Vec<String> = Vec::new();
    for d in scan_dirs() { apps_in(&d, 1, &mut paths); }
    let mut seen: HashSet<String> = paths.iter().cloned().collect();
    if let Ok(o) = std::process::Command::new("/usr/bin/mdfind").arg("kMDItemContentType == 'com.apple.application-bundle'").output() {
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            let p = line.trim();
            let skip = !p.ends_with(".app") || p.matches(".app/").count() > 0 || p.contains("/Library/") && !p.starts_with("/System/Library/CoreServices/Applications/")
                || p.starts_with("/System/Library/") && !p.starts_with("/System/Library/CoreServices/Applications/")
                || p.starts_with("/private/") || p.starts_with("/Volumes/") || p.contains("/.Trash/") || p.contains("/Caskroom/");
            if skip || seen.contains(p) || paths.len() > 20_000 { continue; }
            seen.insert(p.to_string());
            paths.push(p.to_string());
        }
    }
    let mut out = Vec::new();
    let mut ids: HashSet<String> = HashSet::new();
    for p in paths {
        if let Some(a) = read_app(&p) {
            if BUILTIN_BUNDLES.contains(&a.bundle.as_str()) { continue; }
            if ids.insert(a.bundle.to_lowercase()) { out.push(a); }
        }
    }
    out
}
