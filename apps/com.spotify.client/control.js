function run(argv) {
  const app = Application("com.spotify.client");
  const cmd = argv[0];
  if (!app.running()) { if (cmd === "playpause") app.activate(); return; }
  if (cmd === "playpause") app.playpause();
  else if (cmd === "next") app.nextTrack();
  else if (cmd === "prev") app.previousTrack();
}
