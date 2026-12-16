function run() {
  const app = Application("com.if.Amphetamine");
  if (!app.running()) return JSON.stringify([{ text: "Not running" }]);
  let on = false;
  try { on = app.sessionIsActive(); } catch (e) { return JSON.stringify([{ text: "Running" }]); }
  return JSON.stringify([{ text: on ? "Keeping your Mac awake" : "No session" }]);
}
