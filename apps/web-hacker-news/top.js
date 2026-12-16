function sh(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }
var SA = Application.currentApplication(); SA.includeStandardAdditions = true;
var raw = SA.doShellScript("curl -s --max-time 3 'https://hn.algolia.com/api/v1/search?tags=front_page&hitsPerPage=4'");
JSON.stringify(JSON.parse(raw).hits.map(function (h) { return { title: h.title, points: h.points, comments: h.num_comments, id: h.objectID }; }));
