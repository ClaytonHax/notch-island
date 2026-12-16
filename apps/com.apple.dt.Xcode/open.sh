#!/bin/sh
# Open a folder / project / workspace in Xcode (path passed as $1).
[ -n "$1" ] || exit 1
exec open -b com.apple.dt.Xcode "$1"
