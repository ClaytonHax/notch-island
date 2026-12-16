function run() {
  const it = Application('com.googlecode.iterm2');
  it.activate();
  if (it.windows().length === 0) it.createWindowWithDefaultProfile();
  else it.currentWindow().createTabWithDefaultProfile();
}
