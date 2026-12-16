#!/bin/sh
# Open a folder / project / workspace in RustRover (path passed as $1).
[ -n "$1" ] || exit 1
exec open -b com.jetbrains.rustrover "$1"
