var R = Application('Reminders');
var rs = R.reminders.whose({ completed: false });
var names = rs.name(), ids = rs.id(), due = rs.dueDate(), lists = rs.container.name();
var idx = names.map(function (_, i) { return i; }).sort(function (a, b) {
  var x = due[a] ? +due[a] : Infinity, y = due[b] ? +due[b] : Infinity; return x - y;
}).slice(0, 4);
var now = new Date();
JSON.stringify(idx.map(function (i) {
  var d = due[i], when = '';
  if (d) when = d < now ? 'Overdue' : (d.toDateString() === now.toDateString()
    ? d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : d.toLocaleDateString([], { month: 'short', day: 'numeric' }));
  return { id: String(ids[i]), name: names[i], list: lists[i] || '', when: when };
}));
