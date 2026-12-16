# Notch Island

![Notch Island: ask Claude from the MacBook notch](docs/hero.webp)

**The apps you choose, in your MacBook's notch.** Ask Claude, ChatGPT, Perplexity or Siri (with a screenshot when your question is about the screen), control Apple Music and Spotify, see notifications and what's next on your calendar. Hover the notch, pick an app, go.

Written in Rust, talking straight to AppKit and ScreenCaptureKit through [`objc2`](https://github.com/madsmtm/objc2). No Electron, no Swift, no server. Free and open source (MIT).

> Not affiliated with Apple or Anthropic. "Dynamic Island" is Apple's name for the iPhone feature this is inspired by.

## Install

Paste this into **Terminal**:

```bash
curl -fsSL https://raw.githubusercontent.com/ClaytonHax/notch-island/main/install.sh | bash
```

It checks your Mac, asks to open the Claude download page if you don't have the Claude app yet, downloads the latest release, installs it to `~/Applications` and opens it. Then just hover the notch.

<details>
<summary>Prefer to download it yourself?</summary>

1. Download **[NotchIsland.zip](https://github.com/ClaytonHax/notch-island/releases/latest/download/NotchIsland.zip)** and unzip it.
2. Move **Dynamic Island.app** to your Applications folder.
3. The app isn't notarised by Apple, so the first time: right-click it → **Open** → **Open**. (Or System Settings → Privacy & Security → **Open Anyway**.)
</details>

---

## What it does

**Pick your apps.** In Settings, choose which apps live in the island, and in what order:

| App | In the panel | In the closed notch |
|---|---|---|
| **Claude**, **ChatGPT**, **Perplexity** | Ask bar: type or dictate, smart screenshot, ⏎ opens a new chat in the app (or the website if it isn't installed) | spinner → ✓ while it sends |
| **Siri** | Ask bar that types your question to Siri (turn on *Type to Siri*) | |
| **Now Playing** (Apple Music & Spotify) | Artwork, title, play/pause/skip, scrubbable progress | Artwork + equalizer bars tinted from the cover |
| **Notifications** (optional) | Your latest notifications; click one to open its app | New ones drop down from the notch |
| **Calendar** | What's next today and tomorrow | A countdown when an event starts within 10 minutes |

- **Any app in your island.** Settings → **Add Apps…** opens a searchable library (hundreds of curated apps and web services, plus everything installed on your Mac): Mail, WhatsApp, Slack, Spotify, Notes, … Each gets a tab with an Open button, its recent notifications, and (where it has one) a quick action: type and press Return to message, search or add a to-do.
- **Hover to open, click to pin.** Hovering the notch opens on whatever it's showing (the song, the notification) or the app you used last. Switch apps with a click, <kbd>Tab</kbd>, <kbd>⌘1</kbd>–<kbd>⌘9</kbd> or the arrow keys.
- **Screenshots only when they're needed.** As you type, the island guesses whether you're asking about your screen ("what's this error", "explain this") and lights up the camera. Click it to override.
- **Usage wheel** for Claude: your 5-hour and weekly usage, read with a tiny Haiku request at most every few minutes.
- **Updates itself.** When a new version is out, a small prompt drops from the notch: **Update** or **Skip**. Skipped? An arrow stays next to the gear in the panel (and in Settings) for when you're ready.
- **Costs nothing when idle.** No timers or polling while nothing happens: everything is event-driven, frames run only while something moves (synced to the display), and the equalizer animates on the GPU.

## Requirements

- A MacBook with a notch, macOS 14 or later (built and tested on Apple silicon)
- For Claude: the [Claude desktop app](https://claude.ai/download) (or it opens claude.ai), and [Claude Code](https://claude.com/claude-code) for the usage wheel
- Optional: Full Disk Access (Notifications), Calendar access, Automation for Music/Spotify. macOS asks, or the island shows a button
- [Rust](https://rustup.rs) to build it

## Build from source

```bash
git clone https://github.com/ClaytonHax/notch-island.git
cd notch-island

# optional but recommended: a local signing identity so macOS
# remembers permissions across rebuilds (asks for your password once)
bash scripts/make_signing_cert.sh

bash build_app.sh          # builds and installs ~/Applications/Dynamic Island.app
open ~/Applications/"Dynamic Island.app"
```

Open the app again while it's running to get **Settings**: panel size, send automatically, smart screenshots, trackpad haptics, start at login, Quit and Uninstall.

### Permissions

macOS asks the first time you need each one:

| Permission | Why |
|---|---|
| **Screen Recording** | to take the screenshot (ScreenCaptureKit) |
| **Accessibility** | to paste the screenshot and press Enter in Claude |

Without Accessibility it still opens the chat with your message filled in and copies the screenshot; you press ⌘V and Enter yourself.

> **Why the signing script?** macOS ties permissions to an app's code signature. An ad-hoc signed app gets a new signature on every build, so its permissions silently stop applying. Signing with a fixed local certificate keeps them working.

## How it works

```
src/
  main.rs      the island: window, springs, layouts, app tabs and panels, live activities
  pacer.rs     frame pacing: display-synced frames while moving, nothing at all while idle
  apps.rs      the apps the island can host
  ask.rs       ask box helpers, screenshot (ScreenCaptureKit), send pipeline per AI app
  media.rs     Now Playing for Apple Music + Spotify (distributed notifications)
  notifs.rs    notification mirror (Notification Center database, watched with kqueue)
  calendar.rs  upcoming events (EventKit)
  updater.rs   self-updater (GitHub releases)
  chat.rs      Claude Code CLI bridge (used for the usage wheel)
  ring.rs      the custom-drawn usage/progress wheel
  settings.rs  settings storage + window, login item, uninstall
```

- The island is a borderless `NSPanel` at screen-saver level that resizes with a lightly-damped spring. It **ignores mouse events** while closed (so it never steals clicks from the menu bar) and only accepts input while open, or while a prompt sits over the menu bar.
- Notch size comes from `NSScreen.safeAreaInsets` and `auxiliaryTopLeftArea`/`auxiliaryTopRightArea`, so it fits any notched MacBook.
- Nothing polls. Music changes, notifications, calendar edits, mouse movement near the notch and update checks all *push* a wake-up; the island then runs frames at the display's rate until everything settles, and goes back to sleep.
- Sending is a small state machine (never blocking the UI): capture → open the app (deep link, ⌘N, or the website) → paste → Enter → restore your clipboard.
- Screenshots are written to `/tmp`, downscaled, and deleted right after they're pasted.

## Privacy

Nothing goes anywhere except to Claude, through the Claude app you're already signed in to. There's no telemetry and no server. Screenshots are only taken when you send, and they're deleted afterwards.

## Uninstall

Settings → **Uninstall…** removes the app, its settings and the login item (and any Claude Code hooks an older version added). Or delete `~/Applications/Dynamic Island.app` and `~/Library/Application Support/DynamicIsland`.

## License

[MIT](LICENSE) © 2026 Clayton Banks
