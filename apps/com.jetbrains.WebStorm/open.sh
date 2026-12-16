#!/bin/sh
# Open a folder / project / workspace in WebStorm (path passed as $1).
[ -n "$1" ] || exit 1
exec open -b com.jetbrains.WebStorm "$1"
