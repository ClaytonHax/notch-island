function sh(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }
var SA = Application.currentApplication(); SA.includeStandardAdditions = true;
var lines = SA.doShellScript('/bin/df -k').split('\r').slice(1);
var out = [];
lines.forEach(function (l) {
  var m = l.match(/^\/dev\/disk\S+\s+(\d+)\s+\d+\s+(\d+)\s+\S+\s+\d+\s+\d+\s+\S+\s+(\/.*)$/); if (!m) return;
  var mount = m[3];
  if (mount !== '/System/Volumes/Data' && mount.indexOf('/Volumes/') !== 0) return;
  var gb = function (k) { return (k / 1048576).toFixed(0) + ' GB'; };
  out.push({ name: mount === '/System/Volumes/Data' ? 'Macintosh HD' : mount.split('/').pop(), mount: mount, size: gb(m[1]), free: gb(m[2]) });
});
JSON.stringify(out.slice(0, 4));
