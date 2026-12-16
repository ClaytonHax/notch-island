const app = Application.currentApplication();
app.includeStandardAdditions = true;
function sh(c) { return app.doShellScript(c); }
function q(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }

// Return in the field: open a URL as typed, a bare domain as https, anything else as a search. New tab in the running browser.
function run(argv) {
  const t = String(argv[0] || '').trim();
  if (!t) throw new Error('Type a search or a URL');
  let url;
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(t)) url = t;
  else if (!/\s/.test(t) && /^[^\s\/]+\.[a-z]{2,}(:\d+)?(\/\S*)?$/i.test(t)) url = 'https://' + t;
  else url = 'https://www.google.com/search?q=' + encodeURIComponent(t);
  sh('open -b org.mozilla.firefoxdeveloperedition ' + q(url));
}
