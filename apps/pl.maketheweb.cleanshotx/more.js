function run() {
  return JSON.stringify([
    { title: "Capture window", cmd: "capture-window", icon: "macwindow" },
    { title: "Scrolling capture", cmd: "scrolling-capture", icon: "arrow.up.and.down.text.horizontal" },
    { title: "Capture text (OCR)", cmd: "capture-text", icon: "text.viewfinder" },
    { title: "History", cmd: "open-history", icon: "clock.arrow.circlepath" }
  ]);
}
