function sh(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }
var SA = Application.currentApplication(); SA.includeStandardAdditions = true;
var names = SA.doShellScript('/usr/bin/shortcuts list').split('\r').filter(Boolean);
JSON.stringify(names.slice(0, 20).map(function (n) { return { name: n, count: names.length }; }));
