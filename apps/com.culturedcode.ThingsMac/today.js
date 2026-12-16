
function run() {
  const t = Application('com.culturedcode.ThingsMac');
  if (!t.running()) return '[]';
  const todos = t.lists.byName('Today').toDos();
  const out = [];
  for (let i = 0; i < todos.length && out.length < 12; i++) {
    const x = todos[i];
    let status = 'open';
    try { status = x.status(); } catch (e) {}
    if (status !== 'open') continue;
    let where = '';
    try { const p = x.project(); if (p) where = p.name(); } catch (e) {}
    if (!where) { try { const a = x.area(); if (a) where = a.name(); } catch (e) {} }
    out.push({ id: x.id(), name: x.name(), where: where });
  }
  return JSON.stringify(out);
}
