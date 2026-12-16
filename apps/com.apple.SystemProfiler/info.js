function run() {
  const app = Application.currentApplication(); app.includeStandardAdditions = true;
  const sh = c => app.doShellScript(c).trim();
  const chip = sh("/usr/sbin/sysctl -n machdep.cpu.brand_string");
  const gb = Math.round(parseInt(sh("/usr/sbin/sysctl -n hw.memsize"), 10) / 1073741824);
  return JSON.stringify([{ text: chip + " · " + gb + " GB · macOS " + sh("/usr/bin/sw_vers -productVersion") }]);
}
