function sh(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }
var SA = Application.currentApplication(); SA.includeStandardAdditions = true;
var home = SA.doShellScript('echo $HOME');
var lines = SA.doShellScript('ls -t ' + sh(home + '/Downloads') + ' | head -4').split('\r').filter(Boolean);
var out = lines.map(function (n) {
  var t = parseInt(SA.doShellScript('stat -f %m ' + sh(home + '/Downloads/' + n)), 10) * 1000, d = new Date(t);
  return { name: n, when: d.toLocaleDateString([], { month: 'short', day: 'numeric' }) + ' ' + d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) };
});
JSON.stringify(out);
