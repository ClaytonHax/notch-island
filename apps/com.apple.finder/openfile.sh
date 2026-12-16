#!/bin/sh
f="$HOME/Downloads/$1"
[ -e "$f" ] || { echo "Missing: $1" >&2; exit 1; }
open "$f"
