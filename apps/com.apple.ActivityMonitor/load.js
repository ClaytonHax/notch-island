function sh(s) { return "'" + String(s).replace(/'/g, "'\\''") + "'"; }
var SA = Application.currentApplication(); SA.includeStandardAdditions = true;
JSON.stringify([{ load: SA.doShellScript('/usr/sbin/sysctl -n vm.loadavg').replace(/[{}]/g, '').trim().split(/\s+/)[0] }]);
