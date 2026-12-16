// Types the command into the current iTerm2 session and presses Return (only when you press Return in the field).
function run(argv) {
  const cmd = String(argv[0] || '');
  if (!cmd.trim()) throw new Error('Type a command');
  const it = Application('com.googlecode.iterm2');
  it.activate();
  if (it.windows().length === 0) it.createWindowWithDefaultProfile();
  it.currentWindow().currentSession().write({ text: cmd });
}
