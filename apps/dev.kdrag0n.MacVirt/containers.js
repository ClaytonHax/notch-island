const app = Application.currentApplication();
app.includeStandardAdditions = true;
function sh(c) { return app.doShellScript(c); }
function q(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }

function run() {
  const a = Application('dev.kdrag0n.MacVirt');
  if (!a.running()) return '[]';
  let txt = '';
  try {
    txt = sh('export PATH="$PATH:/usr/local/bin:/opt/homebrew/bin:/Applications/Docker.app/Contents/Resources/bin:$HOME/.orbstack/bin"; docker ps --format "{{.Names}}|{{.Status}}|{{.Image}}|{{.ID}}" 2>/dev/null; true');
  } catch (e) { return '[]'; }
  const rows = txt.split(/\r|\n/).filter(Boolean).map(l => { const p = l.split('|'); return { name: p[0], status: p[1], image: p[2], id: p[3] }; });
  return JSON.stringify(rows.slice(0, 20));
}
