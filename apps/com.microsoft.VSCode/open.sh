#!/bin/sh
# Open a folder / project / workspace in Visual Studio Code (path passed as $1).
[ -n "$1" ] || exit 1
exec open -b com.microsoft.VSCode "$1"
