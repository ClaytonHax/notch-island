function s(f, d) { try { return f(); } catch (e) { return d; } }
function fmt(sec) { sec = Math.max(0, Math.floor(sec)); const m = Math.floor(sec / 60), r = sec % 60; return m + ":" + (r < 10 ? "0" : "") + r; }
function run() {
  const app = Application("org.videolan.vlc");
  if (!app.running()) return "[]";
  const name = s(() => app.nameOfCurrentItem(), "");
  if (!name) return "[]";
  const playing = s(() => app.playing(), false);
  const cur = s(() => app.currentTime(), 0), dur = s(() => app.durationOfCurrentItem(), 0);
  return JSON.stringify([{ text: (playing ? "" : "Paused · ") + name, name: name, time: fmt(cur) + (dur > 0 ? " / " + fmt(dur) : ""), state: playing ? "playing" : "paused" }]);
}
