const app = Application.currentApplication();
app.includeStandardAdditions = true;
function sh(c) { return app.doShellScript(c); }
function q(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }


// Recent projects from the newest AndroidStudio config folder (options/recentProjects.xml), most recently opened first.
function load() {
  const home = sh('printf %s "$HOME"');
  const base = home + '/Library/Application Support/Google';
  const dirs = sh('ls -1 ' + q(base) + ' 2>/dev/null; true').split(/\r|\n/).filter(d => /^AndroidStudio\d/.test(d));
  if (!dirs.length) return [];
  dirs.sort((a, b) => a.localeCompare(b, undefined, { numeric: true }));
  let xml;
  try { xml = sh('cat ' + q(base + '/' + dirs[dirs.length - 1] + '/options/recentProjects.xml')); } catch (e) { return []; }
  const items = [];
  xml.split('<entry key="').slice(1).forEach(chunk => {
    const key = chunk.slice(0, chunk.indexOf('"'));
    const ts = /name="projectOpenTimestamp" value="(\d+)"/.exec(chunk);
    if (key.indexOf('$USER_HOME$') === 0 || key[0] === '/') items.push({ p: key.replace('$USER_HOME$', home), ts: ts ? +ts[1] : 0 });
  });
  items.sort((a, b) => b.ts - a.ts);
  const seen = {}, paths = [];
  items.forEach(i => { if (!seen[i.p]) { seen[i.p] = 1; paths.push(i.p); } });
  return shape(paths.slice(0, 30), home);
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
  sh('open -b com.google.android.studio ' + q(target));
}
