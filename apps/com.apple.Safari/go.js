function sh(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }
var SA = Application.currentApplication(); SA.includeStandardAdditions = true;
function run(a) {
  var q = (a[0] || '').trim(); if (!q) return;
  var url = /^[a-z][a-z0-9+.-]*:\/\//i.test(q) ? q
    : (/^[^\s]+\.[a-z]{2,}(\/\S*)?$/i.test(q) ? 'https://' + q : 'https://www.google.com/search?q=' + encodeURIComponent(q));
  SA.doShellScript('open -a Safari ' + sh(url));
}
