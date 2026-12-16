// Opens Image Playground and types the text; you press Return to generate.
function run(a) {
  Application('com.apple.GenerativePlaygroundApp').activate();
  delay(1.2);
  Application('System Events').keystroke(a[0] || '');
}
