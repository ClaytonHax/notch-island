function s(f, d) { try { return f(); } catch (e) { return d; } }
function run() {
  const app = Application("com.spotify.client");
  if (!app.running()) return "[]";
  const st = String(s(() => app.playerState(), "stopped"));
  if (st.indexOf("stop") >= 0) return "[]";
  const t = app.currentTrack();
  const track = s(() => t.name(), ""), artist = s(() => t.artist(), ""), album = s(() => t.album(), "");
  if (!track) return "[]";
  const paused = st.indexOf("paus") >= 0;
  return JSON.stringify([{ text: (paused ? "Paused · " : "") + track + (artist ? " — " + artist : ""), track: track, artist: artist, album: album, state: paused ? "paused" : "playing" }]);
}
