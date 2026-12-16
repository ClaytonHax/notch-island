#!/bin/sh
p="$1"
case "$p" in "~"*) p="$HOME${p#\~}";; esac
[ -e "$p" ] || { echo "No such folder: $1" >&2; exit 1; }
open "$p"
