# Notch Island

![Notch Island: ask Claude from the MacBook notch](docs/hero.webp)

**Ask Claude from your MacBook's notch.** Hover over the notch, type (or dictate) a question, press ⏎. If your question is about what's on your screen, a screenshot goes with it. The message opens as a new chat in the Claude desktop app and sends itself, and a little wheel in the notch shows how much of your Claude usage you've got left.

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

- **Hover to open, click to pin.** Hovering the notch slides the island out with the cursor already in the text box; moving away tucks it back. Clicking keeps it open until <kbd>Esc</kbd> or a click elsewhere.
- **Type or dictate.** The mic button starts macOS dictation right in the box.
- **Screenshots only when they're needed.** As you type, the island guesses whether you're asking about your screen ("what's this error", "explain this", "solve this") and lights up the camera icon. Click it to override. An empty message just sends the screen.
- **Real Claude chats.** Messages open as a new chat in the Claude app (`claude://claude.ai/new?q=…`), the screenshot is pasted in, and Enter is pressed for you, so the conversation lives in Claude and syncs to your phone and the web.
- **Usage wheel.** Shows your 5-hour usage (and weekly in the hint line), turning orange past 70% and red past 90%. It's read from Claude Code's rate-limit events using a tiny Haiku request (~600 tokens), at most every few minutes.
- **Feels native.** Pure black, spring animations, 120 Hz, snaps to whole pixels, and leaves itself out of its own screenshots.

## Requirements

- A MacBook with a notch, macOS 14 or later (built and tested on Apple silicon)
- The [Claude desktop app](https://claude.ai/download), signed in
- [Claude Code](https://claude.com/claude-code), signed in (only used for the usage wheel)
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
  main.rs      the island: window, spring animations, hover/click, input, layout
  ask.rs       key-capable borderless panel, "does this need the screen?",
               ScreenCaptureKit capture, and the send-to-Claude state machine
  chat.rs      Claude Code CLI bridge (used for the usage wheel)
  ring.rs      the custom-drawn usage wheel
  settings.rs  settings storage + window, login item, uninstall
```

- The island is a borderless `NSPanel` at screen-saver level that resizes with a lightly-damped spring. It **ignores mouse events** and polls the cursor instead, so it never steals clicks from the menu bar. It only accepts input while it's open.
- Notch size comes from `NSScreen.safeAreaInsets` and `auxiliaryTopLeftArea`/`auxiliaryTopRightArea`, so it fits any notched MacBook.
- Sending is a small state machine advanced every frame (never blocking the UI): capture → open the `claude://` deep link → wait for Claude to be frontmost → paste → Enter → restore your clipboard.
- Screenshots are written to `/tmp`, downscaled, and deleted right after they're pasted.

## Privacy

Nothing goes anywhere except to Claude, through the Claude app you're already signed in to. There's no telemetry and no server. Screenshots are only taken when you send, and they're deleted afterwards.

## Uninstall

Settings → **Uninstall…** removes the app, its settings and the login item (and any Claude Code hooks an older version added). Or delete `~/Applications/Dynamic Island.app` and `~/Library/Application Support/DynamicIsland`.

## License

[MIT](LICENSE) © 2026 Clayton Banks
