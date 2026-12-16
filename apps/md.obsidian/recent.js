const app = Application.currentApplication();
app.includeStandardAdditions = true;
function sh(c) { return app.doShellScript(c); }
function q(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }

// Recently edited notes in your most recently opened vault (read-only: find + ls).
function run() {
  const home = sh('printf %s "$HOME"');
  let cfg;
  try { cfg = JSON.parse(sh('cat ' + q(home + '/Library/Application Support/obsidian/obsidian.json'))); } catch (e) { return '[]'; }
  const vs = Object.keys(cfg.vaults || {}).map(k => cfg.vaults[k]);
  if (!vs.length) return '[]';
  vs.sort((a, b) => (b.open ? 1 : 0) - (a.open ? 1 : 0) || (b.ts || 0) - (a.ts || 0));
  const v = vs[0].path;
  const files = sh('find ' + q(v) + ' -type f -name "*.md" -not -path ' + q(v + '/.*') + ' -mtime -60 -print0 2>/dev/null | xargs -0 ls -t 2>/dev/null | head -8; true').split(/\r|\n/).filter(Boolean);
  const vault = v.split('/').pop();
  return JSON.stringify(files.map(f => {
    const rel = f.slice(v.length + 1);
    const parts = rel.split('/');
    return { name: parts.pop().replace(/\.md$/, ''), path: f, folder: parts.join('/') || vault, vault: vault };
  }));
}
