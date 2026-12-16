#!/bin/sh
# Open a folder / project / workspace in PyCharm CE (path passed as $1).
[ -n "$1" ] || exit 1
exec open -b com.jetbrains.pycharm.ce "$1"
