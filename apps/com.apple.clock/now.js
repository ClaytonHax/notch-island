var d = new Date();
JSON.stringify([{ text: d.toLocaleDateString([], { weekday: 'long', month: 'short', day: 'numeric' }) + ' · ' + d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) }]);
