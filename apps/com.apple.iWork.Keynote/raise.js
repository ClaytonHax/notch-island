// Brings one document window to the front. args: bundle, document name
function run(a) {
  var app = Application(a[0]); app.activate();
  try { app.windows.byName(a[1]).index = 1; } catch (e) {}
}
