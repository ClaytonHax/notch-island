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
| `main.rs` | Island: `KeyPanel` window, springs, 120 Hz `NSTimer` tick, hover/click (polled, the panel ignores mouse events unless open), layout, focus, settings window wiring |
| `ask.rs` | `KeyPanel` (borderless panel that can become key), `wants_screen()` heuristic, ScreenCaptureKit `capture_async()`, `SendJob` state machine (claude:// deep link → wait for Claude frontmost → ⌘V screenshot → Return → restore clipboard) |
| `chat.rs` | Claude Code CLI bridge. Now only `ping_usage()`: a ~600-token Haiku `claude -p` call that reads `rate_limit_event` for the usage wheel. `Runner` (streaming answers) is unused |
| `ring.rs` | Custom-drawn usage wheel (`define_class!` NSView with `drawRect:`) |
| `settings.rs` | Settings JSON (`~/Library/Application Support/DynamicIsland/settings.json`), Settings window, login item (LaunchAgent), uninstall |

objc2 0.6 / objc2-app-kit 0.3. Common compile fixes: import `AllocAnyThread` / `MainThreadOnly` for `::alloc`; methods taking colours/fonts want `&NSColor`, so bind `Retained<…>` to a `let` before passing `Some(&x)`.

## Gotchas (learned the hard way)

- **Permissions are tied to the code signature.** `build_app.sh` signs with the local identity **"Dynamic Island Dev"** (self-signed, trusted for code signing in the login keychain; `scripts/make_signing_cert.sh`). With an ad-hoc signature every build gets a new cdhash, and Screen Recording / Accessibility silently stop applying even though System Settings shows them on. Check with `codesign -dr - ~/Applications/"Dynamic Island.app"`: it should say `certificate leaf`, not `cdhash`. Reset with `tccutil reset All com.clayton.dynamicisland`.
- **Screenshots must stay in-process (ScreenCaptureKit).** The old `screencapture` CLI made the permission prompt vanish because the child process exited.
- **Never redraw every frame.** Setting a view's frame/colour/border/image each tick makes WindowServer repaint 120×/s (this once cost ~25% CPU and lagged the Mac). Only touch views when values change (`place()`, `last_shape`, `vis_cache`), and keep `is_quiet()` idle-throttling working. Check with `top -l 2 -s 3 -stats pid,cpu,command | egrep 'WindowServer|notch-island'`: idle should be ≈1%.
- **Focus:** a hidden view can't become first responder, so the field is focused via `want_focus` → `apply_focus()` once visible. Don't hide/re-show (`orderOut`/`orderFront`) the panel to drop key status; it flashes.
- **No Claude Code hooks.** An old version added `notch-island hook` hooks to `~/.claude/settings.json`; they relaunched the app and popped Settings. They've been removed, and the binary ignores a `hook` argument. Don't add hooks back.
- The bundle is still named **Dynamic Island.app** with id `com.clayton.dynamicisland`. Renaming resets permissions. ("Dynamic Island" is Apple's term, so consider renaming before wider sharing.)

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
