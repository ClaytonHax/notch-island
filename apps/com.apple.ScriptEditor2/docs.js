var app = Application('com.apple.ScriptEditor2');
var names = [];
try { names = app.documents.name(); } catch (e) {}
JSON.stringify(names.slice(0, 8).map(function (n) { return { name: n, bundle: 'com.apple.ScriptEditor2' }; }));
