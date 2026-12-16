#!/bin/sh
# Recently edited Bear notes (read-only query of Bear's own database).
DB="$HOME/Library/Group Containers/9K33E3U3T4.net.shinyfrog.bear/Application Data/database.sqlite"
[ -f "$DB" ] || { echo '[]'; exit 0; }
out=$(/usr/bin/sqlite3 -readonly -json "$DB" "select ZUNIQUEIDENTIFIER as id, coalesce(nullif(ZTITLE,''),'Untitled') as title, strftime('%b %d', ZMODIFICATIONDATE+978307200, 'unixepoch', 'localtime') as edited from ZSFNOTE where ZTRASHED=0 and ZARCHIVED=0 and ZPERMANENTLYDELETED=0 order by ZMODIFICATIONDATE desc limit 8" 2>/dev/null) || { echo '[]'; exit 0; }
[ -n "$out" ] && echo "$out" || echo '[]'
