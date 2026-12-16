function run() {
  const app = Application("com.utmapp.UTM");
  if (!app.running()) return "[]";
  return JSON.stringify(app.virtualMachines().map(v => ({ name: v.name(), status: String(v.status()) })));
}
