# Notch Island — notes for Claude Code

A macOS notch app in Rust. Hover/click the MacBook notch → a chat bar drops down → the message (plus a screenshot when the question is about the screen) is sent to the **Claude desktop app** as a new chat. A small wheel shows Claude usage. Public repo: `ClaytonHax/notch-island` (MIT).

## Build, install, restart

```bash
bash build_app.sh   # cargo build --release + bundle to ~/Applications/Dynamic Island.app + codesign
pkill -f "Dynamic Island.app/Contents/MacOS/notch-island"; rm -f /tmp/notch-island.sock
open ~/Applications/"Dynamic Island.app" --args --background
```

- Always run `build_app.sh` with `bash` (the exec bit sometimes gets lost).
- Launch with `--args --background`. A plain launch while it's already running opens Settings, by design; a plain fresh launch never opens Settings.
- Rust is from Homebrew (`/opt/homebrew/bin/cargo`).

## Code map (`src/`)

| File | What |
|---|---|
| `main.rs` | Island UI: `KeyPanel` window, springs, layouts (Idle / Compact live activity / Banner / update Prompt / Open), app tabs in the left "ear", per-app panels (ask bar, Now Playing, Notifications, Calendar, `layout_custom` for library apps: icon, Open pill, quick-action field that reuses the ask field + history, that app's recent notifications), hit-testing, settings wiring. `tick()` returns `pacer::Wants` |
| `pacer.rs` | Frame pacing: CADisplayLink while animating, one coalesced NSTimer for `After(d)`, nothing at all when `Idle`. Wakes on mouse near the zone (global/local NSEvent monitors), `Waker::wake()` (any thread), `Handle::wake_now()`. Queues clicks (`take_events`). `NI_PACER_DEBUG=1` prints tick rates |
| `apps.rs` | `AppId` (built-ins `AppId::BUILTIN`, plus `AppId::Custom(u16)`: an index into an append-only registry, interned by key `app:<bundle id>` / `web:<slug>`, strings leaked once so the id stays `Copy`): keys, titles, accents, bundles, icons, quick `Action`s (`{q}` URL templates), `open_app` / `run_action` |
| `catalog.rs` | App catalog: the curated table `CURATED` (600+ entries: name, bundle id or "" if unsure, web URL, category, quick action, accent) and the installed-app scan (`scan_installed`: standard folders + Spotlight, background thread only) |
| `packs.rs` | App packs (see `apps/SCHEMA.md`): index + per-app packs downloaded from the repo's `apps/` on add (sha256-verified), run off-thread with a 4 s timeout; generic features for every app (menu-command search via AX, windows, recent docs). `NI_PACKS_BASE=file:///…/apps` tests unpublished packs (copy them out of ~/Documents first: the app can't read it) |
| `library.rs` | App Library window (Settings → Add Apps…): `NSTableView` with a data source (`define_class!`), search + category filter, lazy cached icons. Adds go through `take_adds()` → `Island::add_apps`. Nothing runs while closed; the scan runs when it opens (and only if the apps folders changed) |
| `ask.rs` | `KeyPanel`, `wants_screen()`, ScreenCaptureKit `capture_async(path, waker)`, `SendJob` per-target plans (deep link / activate + ⌘N + paste / web URL / Siri via Type to Siri), `send_target_hint()` |
| `media.rs` | Now Playing for Music + Spotify: distributed notifications (push), osascript only on change/commands, artwork to ~/Library/Caches/DynamicIsland |
| `notifs.rs` | Mirrors notifications from the usernoted SQLite DB (needs Full Disk Access), kqueue-watched, no polling |
| `calendar.rs` | EventKit upcoming events; refresh on store change (debounced) + next boundary |
| `updater.rs` | Sparkle-style updater: GitHub releases via curl, Skip persists in updater.json, download → verify → swap bundle → relaunch (`should_quit()`) |
| `chat.rs` | `ping_usage()`: ~600-token Haiku `claude -p` call for the usage wheel. `Runner` is unused |
| `ring.rs` | Custom-drawn usage/progress wheel |
| `settings.rs` | Settings JSON (`apps` order + on/off, `last_app`, `music_live`, `notif_banners`, …), Settings window (app picker, Updates card), login item, uninstall |

objc2 0.6 / objc2-app-kit 0.3. Common compile fixes: import `AllocAnyThread` / `MainThreadOnly` for `::alloc`; methods taking colours/fonts want `&NSColor`, so bind `Retained<…>` to a `let` before passing `Some(&x)`.

## Gotchas (learned the hard way)

- **Permissions are tied to the code signature.** `build_app.sh` signs with the local identity **"Dynamic Island Dev"** (self-signed, trusted for code signing in the login keychain; `scripts/make_signing_cert.sh`). With an ad-hoc signature every build gets a new cdhash, and Screen Recording / Accessibility silently stop applying even though System Settings shows them on. Check with `codesign -dr - ~/Applications/"Dynamic Island.app"`: it should say `certificate leaf`, not `cdhash`. Reset with `tccutil reset All com.clayton.dynamicisland`.
- **Screenshots must stay in-process (ScreenCaptureKit).** The old `screencapture` CLI made the permission prompt vanish because the child process exited.
- **Idle must cost ~0%.** Nothing polls: backends push and call `Waker::wake()`; `tick()` returns `Idle` unless something moves or is time-based (`After`). New time-based state must feed `soon(..)` in `tick()`, or it will look stuck when idle. Animations that loop forever (equalizer bars) use Core Animation, not frames.
- **Never redraw every frame.** Setting a view's frame/colour/border/image each tick makes WindowServer repaint 120×/s (this once cost ~25% CPU and lagged the Mac). Only touch views when values change (`place()`, `last_shape`, `vis_cache`), and keep `is_quiet()` idle-throttling working. Check with `top -l 2 -s 3 -stats pid,cpu,command | egrep 'WindowServer|notch-island'`: idle should be ≈1%.
- **Never let the island take focus mid-send.** `SendJob` presses real keys; if the island reopens under the pointer it catches its own Return and sends an empty message with a screenshot. `sending()` / `hover_hold` block reopening, and `target_in_front()` guards every key. Launch with `NI_DEBUG=1` to log why a screenshot was attached.
- **Focus:** a hidden view can't become first responder, so the field is focused via `want_focus` → `apply_focus()` once visible. Don't hide/re-show (`orderOut`/`orderFront`) the panel to drop key status; it flashes.
- **No Claude Code hooks.** An old version added `notch-island hook` hooks to `~/.claude/settings.json`; they relaunched the app and popped Settings. They've been removed, and the binary ignores a `hook` argument. Don't add hooks back.
- **Updates replace the bundle with the ad-hoc signed release**, so Screen Recording / Accessibility have to be granted again after an update, except on a Mac with the "Dynamic Island Dev" identity, where `updater.rs` re-signs the download. `install.sh` does not re-sign. Keep `Cargo.toml` `version` and `build_app.sh`'s `CFBundleShortVersionString` in step: the updater compares against `CARGO_PKG_VERSION`.
- The bundle is still named **Dynamic Island.app** with id `com.clayton.dynamicisland`. Renaming resets permissions. ("Dynamic Island" is Apple's term, so consider renaming before wider sharing.)

## App packs

Edit packs under `apps/<dir>/`, bump that pack's `version`, then run `python3 scripts/build_app_index.py` (validates + writes `apps/index.json`). Packs go live when pushed to `main`; installed islands pick them up on their next update check.

## Releasing

```bash
git push
R=$(mktemp -d); cp -R ~/Applications/"Dynamic Island.app" "$R/"
codesign --force --deep --sign - "$R/Dynamic Island.app"   # releases are ad-hoc signed (the dev cert is local only)
(cd "$R" && ditto -c -k --sequesterRsrc --keepParent "Dynamic Island.app" NotchIsland.zip)
gh release create vX.Y.Z "$R/NotchIsland.zip" --title "Notch Island X.Y.Z" --notes "…"
```

`install.sh` always downloads `releases/latest/download/NotchIsland.zip`. Test it without touching the installed copy: `NI_DIR=/tmp/ni-test NI_YES=1 NI_NO_OPEN=1 bash install.sh`.

The portfolio entry lives in `~/Documents/coders/portfollio/src/data/{projects,cases}.ts` (id `notch-island`).
