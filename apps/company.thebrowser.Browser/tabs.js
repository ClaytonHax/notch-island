// Tabs of the front window (read-only).
function hostOf(u) { return String(u || '').replace(/^[a-z]+:\/\//i, '').split('/')[0]; }
function run() {
  const b = Application('company.thebrowser.Browser');
  if (!b.running()) return '[]';
  if (b.windows().length === 0) return '[]';
  const w = b.windows[0];
  const titles = w.tabs.title(), urls = w.tabs.url();
  let act = 0;
  try { act = w.activeTabIndex(); } catch (e) {}
  return JSON.stringify(titles.slice(0, 30).map((t, i) => ({ i: i + 1, title: t || urls[i] || 'Untitled', host: hostOf(urls[i]), current: (i + 1 === act) ? 'current' : '' })));
}
