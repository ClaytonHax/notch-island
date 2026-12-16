function sh(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }
var SA = Application.currentApplication(); SA.includeStandardAdditions = true;
var raw = SA.doShellScript("curl -s --max-time 3 -A 'DynamicIsland/1.0' 'https://www.reddit.com/r/popular/hot.json?limit=4'");
var kids = JSON.parse(raw).data.children;
JSON.stringify(kids.map(function (c) { var d = c.data; return { title: d.title, sub: d.subreddit, score: d.score, link: 'https://www.reddit.com' + d.permalink }; }));
