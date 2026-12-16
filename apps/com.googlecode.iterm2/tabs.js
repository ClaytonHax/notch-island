function run() {
  const it = Application('com.googlecode.iterm2');
  if (!it.running()) return '[]';
  const out = [];
  it.windows().forEach((w, wi) => {
    const id = w.id();
    w.tabs().forEach((t, ti) => {
      let name = '';
      try { name = t.currentSession().name(); } catch (e) {}
      out.push({ win: id, tab: ti + 1, name: name || 'Shell', where: 'Window ' + (wi + 1) + ', tab ' + (ti + 1) });
    });
  });
  return JSON.stringify(out.slice(0, 20));
}
