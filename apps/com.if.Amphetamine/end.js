function run() {
  const app = Application("com.if.Amphetamine");
  if (!app.running()) return;
  app.endSession();
}
