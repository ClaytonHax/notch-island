function run(argv) {
  const app = Application("org.videolan.vlc");
  const cmd = argv[0];
  if (!app.running()) { if (cmd === "play") app.activate(); return; }
  if (cmd === "play") app.play();          // VLC's play toggles play/pause
  else if (cmd === "next") app.next();
  else if (cmd === "previous") app.previous();
  else if (cmd === "fullscreen") app.fullscreen();
}
