function run(argv) {
  const it = Application('com.googlecode.iterm2');
  const w = it.windows.byId(+argv[0]);
  w.select();
  w.tabs[+argv[1] - 1].select();
  it.activate();
}
