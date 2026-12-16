ObjC.import("Foundation");
function run() {
  const app = Application.currentApplication(); app.includeStandardAdditions = true;
  let out = "";
  try { out = app.doShellScript("/usr/bin/curl -s -m 2 http://127.0.0.1:11434/api/tags"); } catch (e) { return "[]"; }
  let j; try { j = JSON.parse(out); } catch (e) { return "[]"; }
  const ms = j.models || [];
  return JSON.stringify(ms.map(m => ({ name: m.name, size: (m.size / 1e9).toFixed(1) + " GB", count: ms.length })));
}
