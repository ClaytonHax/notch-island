var T = Application('Terminal');
var ns = T.windows.name(), ids = T.windows.id();
JSON.stringify(ns.slice(0, 6).map(function (n, i) { return { name: n, id: String(ids[i]) }; }));
