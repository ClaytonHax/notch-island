// Adds to the OmniFocus inbox when you press Return in the field.
function run(argv) {
  const name = String(argv[0] || '').trim();
  if (!name) throw new Error('Type a task');
  const of = Application('com.omnigroup.OmniFocus4');
  of.defaultDocument.inboxTasks.push(of.InboxTask({ name: name }));
}
