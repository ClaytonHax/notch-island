// Creates a blank document when you press the button.
function run() {
  const a = Application('com.microsoft.Word');
  a.activate();
  a.documents.push(a.Document());
}
