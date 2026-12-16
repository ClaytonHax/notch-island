const app = Application.currentApplication();
app.includeStandardAdditions = true;
function sh(c) { return app.doShellScript(c); }
function q(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }

// Return in the field creates a note; start with "?" to search instead. Nothing runs until you press Return.
function run(argv) {
  const t = String(argv[0] || '').trim();
  if (!t) throw new Error('Type a note, or ?text to search');
  let url;
  if (t[0] === '?') {
    const s = t.slice(1).trim();
    if (!s) throw new Error('Type something to search for');
    url = 'drafts://x-callback-url/search?query=' + encodeURIComponent(s);
  } else {
    url = 'drafts://x-callback-url/create?text=' + encodeURIComponent(t);
  }
  sh('open ' + q(url));
}
