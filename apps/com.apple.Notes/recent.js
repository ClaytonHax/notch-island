var N = Application('Notes');
var ns = N.notes;
var names = ns.name(), ids = ns.id(), mods = ns.modificationDate();
var idx = names.map(function (_, i) { return i; }).sort(function (a, b) { return mods[b] - mods[a]; }).slice(0, 4);
var now = new Date();
JSON.stringify(idx.map(function (i) {
  var d = mods[i];
  var when = d.toDateString() === now.toDateString()
    ? 'Today ' + d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
    : d.toLocaleDateString([], { month: 'short', day: 'numeric' });
  return { id: String(ids[i]), name: names[i] || 'Untitled', when: when };
}));
