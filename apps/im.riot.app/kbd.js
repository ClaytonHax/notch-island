// Activates the app, presses a shortcut, optionally types text. args: bundle, mods (cmd+opt), key, text
function run(a) {
  var mods = (a[1] || '').split('+').filter(Boolean), key = a[2], q = a[3] || '';
  Application(a[0]).activate();
  delay(0.6);
  var se = Application('System Events');
  var map = { cmd: 'command down', opt: 'option down', shift: 'shift down', ctrl: 'control down' };
  var using = mods.map(function (m) { return map[m]; });
  if (using.length) se.keystroke(key, { using: using }); else se.keystroke(key);
  if (q) { delay(0.3); se.keystroke(q); }
}
