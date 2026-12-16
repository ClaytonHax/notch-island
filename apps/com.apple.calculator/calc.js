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
function run(a) {
  var raw = (a[0] || '').trim();
  var e = raw.replace(/[×x]/gi, '*').replace(/÷/g, '/').replace(/\^/g, '**').replace(/,/g, '').replace(/\s+/g, '');
  if (!e || !/^[0-9+\-*\/().]+$/.test(e) || e.length > 80) throw new Error('Numbers and + - * / ^ ( ) only');
  var v;
  try { v = Function('"use strict"; return (' + e + ')')(); } catch (err) { throw new Error('Cannot calculate that'); }
  if (typeof v !== 'number' || !isFinite(v)) throw new Error('Cannot calculate that');
  var res = String(Math.round(v * 1e10) / 1e10);
  var h = readJSON(DIR + '/calc-history.json'); h.unshift({ expr: raw, result: res });
  writeJSON(DIR + '/calc-history.json', h.slice(0, 8));
  Application.currentApplication().includeStandardAdditions = true;
  Application.currentApplication().setTheClipboardTo(res);
}
