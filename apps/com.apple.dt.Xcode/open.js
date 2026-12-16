const app = Application.currentApplication();
app.includeStandardAdditions = true;
function sh(c) { return app.doShellScript(c); }
function q(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }


// Projects Xcode has built: each DerivedData/<name>-<hash>/info.plist records WorkspacePath. Newest build first.
function load() {
  const home = sh('printf %s "$HOME"');
  const root = home + '/Library/Developer/Xcode/DerivedData';
  const dirs = sh('ls -1t ' + q(root) + ' 2>/dev/null; true').split(/\r|\n/).filter(d => d && d !== 'ModuleCache.noindex' && d !== 'SDKStatCaches.noindex');
  const out = [], seen = {};
  for (const d of dirs.slice(0, 25)) {
    let p = '';
    try { p = sh('/usr/bin/plutil -extract WorkspacePath raw -o - ' + q(root + '/' + d + '/info.plist') + ' 2>/dev/null; true'); } catch (e) {}
    if (!p || seen[p]) continue;
    if (sh('[ -e ' + q(p) + ' ] && echo y; true') !== 'y') continue;
    seen[p] = 1;
    out.push({ name: p.split('/').pop().replace(/\.(xcworkspace|xcodeproj)$/, ''), path: p, dir: p.split('/').slice(0, -1).join('/').replace(home, '~'), icon: 'hammer' });
  }
  return out;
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
  sh('open -b com.apple.dt.Xcode ' + q(target));
}
