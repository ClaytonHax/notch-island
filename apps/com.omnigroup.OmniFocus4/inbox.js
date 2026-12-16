function run() {
  const of = Application('com.omnigroup.OmniFocus4');
  if (!of.running()) return '[]';
  const tasks = of.defaultDocument.inboxTasks();
  const out = [];
  for (let i = 0; i < tasks.length && out.length < 12; i++) {
    const t = tasks[i];
    let done = false;
    try { done = t.completed(); } catch (e) {}
    if (done) continue;
    out.push({ id: t.id(), name: t.name() });
  }
  return JSON.stringify(out);
}
