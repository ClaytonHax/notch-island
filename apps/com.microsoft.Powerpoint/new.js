// Creates a blank presentation when you press the button.
function run() {
  const a = Application('com.microsoft.Powerpoint');
  a.activate();
  a.presentations.push(a.Presentation());
}
