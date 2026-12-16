#!/bin/sh
# Open a folder / project / workspace in PhpStorm (path passed as $1).
[ -n "$1" ] || exit 1
exec open -b com.jetbrains.PhpStorm "$1"
