#!/bin/sh
# Open a folder / project / workspace in IntelliJ IDEA CE (path passed as $1).
[ -n "$1" ] || exit 1
exec open -b com.jetbrains.intellij.ce "$1"
