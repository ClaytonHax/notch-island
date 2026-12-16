// Creates a blank workbook when you press the button.
function run() {
  const a = Application('com.microsoft.Excel');
  a.activate();
  a.workbooks.push(a.Workbook());
}
