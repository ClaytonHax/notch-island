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

function run() { return JSON.stringify(load()); }
