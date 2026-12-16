var Mail = Application('Mail');
var ms = Mail.inbox.messages.whose({ readStatus: false });
var ids = ms.id().slice(0, 4);
var now = new Date(), out = [];
ids.forEach(function (id) {
  var m = Mail.inbox.messages.byId(id);
  var d = m.dateReceived(), from = m.sender() || '';
  from = from.replace(/\s*<.*>\s*$/, '').replace(/"/g, '') || from;
  var when = d.toDateString() === now.toDateString()
    ? d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
    : d.toLocaleDateString([], { month: 'short', day: 'numeric' });
  out.push({ id: String(id), subject: m.subject() || '(no subject)', from: from, when: when });
});
JSON.stringify(out);
