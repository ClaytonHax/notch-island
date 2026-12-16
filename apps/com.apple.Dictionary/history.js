ObjC.import('Foundation');
var DIR = ObjC.unwrap($.NSHomeDirectory()) + '/Library/Caches/DynamicIsland';
function readJSON(p) {
  var s = $.NSString.stringWithContentsOfFileEncodingError(p, $.NSUTF8StringEncoding, null);
  try { return JSON.parse(ObjC.unwrap(s)); } catch (e) { return []; }
}
function writeJSON(p, v) {
  $.NSFileManager.defaultManager.createDirectoryAtPathWithIntermediateDirectoriesAttributesError(DIR, true, $(), null);
  $(JSON.stringify(v)).writeToFileAtomicallyEncodingError(p, true, $.NSUTF8StringEncoding, null);
}
JSON.stringify(readJSON(DIR + '/dict-history.json').slice(0, 4));
