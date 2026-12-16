var S = Application('Safari');
var out = [];
if (S.windows.length > 0) {
  var ts = S.windows[0].tabs;
  var names = ts.name(), urls = ts.url();
  names.forEach(function (n, i) {
    var host = ''; try { host = (urls[i] || '').replace(/^https?:\/\//, '').split('/')[0].replace(/^www\./, ''); } catch (e) {}
    out.push({ index: i + 1, title: n || host || 'Untitled', host: host, count: names.length });
  });
}
if (!out.length) out.push({ count: 0, title: '', host: '', index: 0 });
JSON.stringify(out.length === 1 && out[0].index === 0 ? [] : out);
