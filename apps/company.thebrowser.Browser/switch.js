// Switches to tab number argv[0] in the front window and brings the browser forward.
function run(argv) {
  const b = Application('company.thebrowser.Browser');
  const n = +argv[0];
  const w = b.windows[0];
  try { w.activeTabIndex = n; } catch (e) { w.tabs[n - 1].select(); }
  b.activate();
}
