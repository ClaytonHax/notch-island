function run(argv) {
  Application('com.runningwithcrayons.Alfred').search(String(argv[0] || ''));
}
