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
ObjC.import('CoreServices');
function run(a) {
  var w = (a[0] || '').trim(); if (!w) return;
  var r = $.DCSCopyTextDefinition(null, $(w), { location: 0, length: w.length });
  var d = '';
  try { d = ObjC.unwrap(r); } catch (e) {}
  if (!d) throw new Error('No definition for "' + w + '"');
  d = String(d).replace(/\s+/g, ' ');
  var h = readJSON(DIR + '/dict-history.json').filter(function (x) { return x.word !== w; });
  h.unshift({ word: w, def: d.slice(0, 220) });
  writeJSON(DIR + '/dict-history.json', h.slice(0, 8));
}
