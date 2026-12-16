#!/bin/sh
# Open a folder / project / workspace in Cursor (path passed as $1).
[ -n "$1" ] || exit 1
exec open -b com.todesktop.230313mzl4w4u92 "$1"
