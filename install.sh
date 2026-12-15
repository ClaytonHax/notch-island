#!/bin/bash
# Notch Island installer
#   curl -fsSL https://raw.githubusercontent.com/ClaytonHax/notch-island/main/install.sh | bash
#
# Env overrides (for testing): NI_DIR (install folder), NI_YES=1 (answer yes), NI_NO_OPEN=1 (don't launch)
set -euo pipefail

REPO="ClaytonHax/notch-island"
ZIP_URL="https://github.com/$REPO/releases/latest/download/NotchIsland.zip"
APP="Dynamic Island.app"
DEST="${NI_DIR:-$HOME/Applications}"

b=$'\033[1m'; d=$'\033[2m'; o=$'\033[38;5;209m'; r=$'\033[0m'
say()  { printf "%s\n" "$*"; }
fail() { printf "\n%s✗ %s%s\n" "$o" "$*" "$r"; exit 1; }
ask()  {
  if [ "${NI_YES:-}" = 1 ]; then return 0; fi
  local a; printf "%s %s[y/N]%s " "$1" "$d" "$r"
  { read -r a </dev/tty; } 2>/dev/null || a=""
  [[ "$a" =~ ^[Yy] ]]
}

say ""
say "${b}${o}◖ Notch Island ◗${r}  ${d}ask Claude from your MacBook notch${r}"
say ""

[ "$(uname -s)" = "Darwin" ] || fail "Notch Island only runs on macOS."
[ "$(uname -m)" = "arm64" ]  || fail "Notch Island needs an Apple silicon MacBook (the ones with a notch)."
major=$(sw_vers -productVersion | cut -d. -f1)
[ "$major" -ge 14 ] || fail "Notch Island needs macOS 14 or later (you have $(sw_vers -productVersion))."

# --- the Claude desktop app is required ---
if [ ! -d "/Applications/Claude.app" ] && [ ! -d "$HOME/Applications/Claude.app" ]; then
  say "${b}The Claude app isn't installed.${r}"
  say "Notch Island sends your questions to the Claude desktop app, so you'll need it."
  if ask "Open the Claude download page now?"; then
    open "https://claude.ai/download"
    say "${d}Install Claude, sign in, then come back here.${r}"
  fi
  if ! ask "Install Notch Island anyway?"; then say "No problem, run this again once Claude is installed."; exit 0; fi
  say ""
fi

# --- Claude Code is optional (powers the usage wheel) ---
has_cc=0
for p in "$HOME/.local/bin/claude" "$HOME/.claude/local/claude" /opt/homebrew/bin/claude /usr/local/bin/claude; do
  [ -x "$p" ] && has_cc=1
done
command -v claude >/dev/null 2>&1 && has_cc=1
if [ "$has_cc" = 0 ]; then
  say "${d}Optional: Claude Code isn't installed. Everything works without it, except the usage wheel.${r}"
  if ask "Open the Claude Code install page?"; then open "https://claude.com/claude-code"; fi
  say ""
fi

# --- download & install ---
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
say "Downloading…"
curl -fsSL "$ZIP_URL" -o "$tmp/ni.zip" || fail "Download failed. Check your connection and try again."
ditto -x -k "$tmp/ni.zip" "$tmp" || fail "Couldn't unpack the download."
[ -d "$tmp/$APP" ] || fail "The download didn't contain the app."

if [ -z "${NI_DIR:-}" ]; then   # don't touch a running copy when test-installing elsewhere
  pkill -f "$APP/Contents/MacOS/notch-island" 2>/dev/null || true
  rm -f /tmp/notch-island.sock
fi
mkdir -p "$DEST"
rm -rf "$DEST/$APP"
mv "$tmp/$APP" "$DEST/$APP"
xattr -dr com.apple.quarantine "$DEST/$APP" 2>/dev/null || true

say "${o}✓${r} Installed to ${b}$DEST/$APP${r}"
say ""
say "  • ${b}Hover the notch${r} (or click it), type or dictate, press ⏎."
say "  • macOS will ask for ${b}Screen Recording${r} and ${b}Accessibility${r} the first time — allow both."
say "  • Open the app again any time for Settings (and Uninstall)."
say ""
[ "${NI_NO_OPEN:-}" = 1 ] || open "$DEST/$APP"
