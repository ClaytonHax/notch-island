function run(a) {
  var T = Application('TextEdit'); T.activate();
  T.documents.push(T.Document({ text: a[0] || '' }));
}
