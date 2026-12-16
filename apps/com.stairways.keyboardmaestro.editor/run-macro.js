function run(argv) {
  const name = (argv[0] || "").trim();
  if (!name) return;
  const engine = Application("com.stairways.keyboardmaestro.engine");
  engine.doScript(name);
}
