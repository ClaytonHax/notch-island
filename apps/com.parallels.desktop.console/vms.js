function run() {
  const app = Application.currentApplication(); app.includeStandardAdditions = true;
  let out;
  try { out = app.doShellScript("export PATH=/usr/local/bin:/opt/homebrew/bin:$PATH; prlctl list -a -j"); } catch (e) { return "[]"; }
  let vms; try { vms = JSON.parse(out); } catch (e) { return "[]"; }
  const running = vms.filter(v => v.status === "running").length;
  const summary = running + " of " + vms.length + " running";
  return JSON.stringify(vms.filter(v => v.status !== "running").map(v => ({ name: v.name, uuid: v.uuid, status: v.status, summary: summary })).concat(vms.length && vms.every(v => v.status === "running") ? [{ name: "All VMs running", uuid: "", status: "", summary: summary }] : []));
}
