function sh(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }
var SA = Application.currentApplication(); SA.includeStandardAdditions = true;
var lines = SA.doShellScript('/bin/ps -Ao pcpu=,rss=,comm= -r | head -4').split('\r');
JSON.stringify(lines.map(function (l) {
  var m = l.trim().match(/^(\S+)\s+(\d+)\s+(.*)$/); if (!m) return null;
  return { cpu: m[1], mem: Math.round(m[2] / 1024), name: m[3].split('/').pop() };
}).filter(Boolean));
