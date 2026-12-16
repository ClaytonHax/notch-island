const app = Application.currentApplication();
app.includeStandardAdditions = true;
function sh(c) { return app.doShellScript(c); }
function q(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }


// Recent folders/workspaces: the "Open Recent" menu snapshot VS Code keeps in storage.json, then every
// workspace it has ever associated with a profile (newest last, so reversed).
function load() {
  const home = sh('printf %s "$HOME"');
  let d;
  try { d = JSON.parse(sh('cat ' + q(home + '/Library/Application Support/Cursor/User/globalStorage/storage.json'))); } catch (e) { return []; }
  const seen = {}, paths = [];
  function add(p) { if (p && !seen[p]) { seen[p] = 1; paths.push(p); } }
  (function walk(o) {
    if (!o || typeof o !== 'object') return;
    if ((o.id === 'openRecentFolder' || o.id === 'openRecentWorkspace') && o.uri && o.uri.scheme === 'file') add(o.uri.path);
    for (const k in o) walk(o[k]);
  })(d.lastKnownMenubarData || {});
  Object.keys((d.profileAssociations || {}).workspaces || {}).reverse().forEach(u => {
    if (u.indexOf('file://') === 0) { try { add(decodeURIComponent(u.slice(7))); } catch (e) {} }
  });
  return shape(paths.slice(0, 40), home);
}

function shape(paths, home) {
  const lines = sh('for p in ' + paths.map(q).join(' ') + '; do [ -e "$p" ] && printf "%s\\n" "$p"; done; true').split(/\r|\n/).filter(Boolean);
  return lines.map(p => {
    const base = p.split('/').pop().replace(/\.code-workspace$/, '');
    const dir = p.split('/').slice(0, -1).join('/').replace(home, '~');
    return { name: base, path: p, dir: dir, icon: /\.code-workspace$/.test(p) ? 'rectangle.3.group' : 'folder' };
  });
}

function run(argv) {
  const text = String(argv[0] || '').trim();
  if (!text) throw new Error('Type a folder name or a path');
  const home = sh('printf %s "$HOME"');
  let target = null;
  if (text[0] === '/' || text[0] === '~') {
    const p = text[0] === '~' ? home + text.slice(1) : text;
    if (sh('[ -e ' + q(p) + ' ] && echo y; true') === 'y') target = p;
  }
  if (!target) {
    const words = text.toLowerCase().split(/\s+/);
    const hit = load().find(r => { const h = (r.name + ' ' + r.dir).toLowerCase(); return words.every(w => h.indexOf(w) >= 0); });
    if (hit) target = hit.path;
  }
  if (!target) throw new Error('No recent project matches "' + text + '"');
  sh('open -b com.todesktop.230313mzl4w4u92 ' + q(target));
}
