#!/bin/sh
# Runs a shortcut: exact name (case-insensitive), else a single substring match.
q="$1"
[ -n "$q" ] || exit 0
all=$(/usr/bin/shortcuts list)
hit=$(printf '%s\n' "$all" | grep -ixF -- "$q" | head -1)
if [ -z "$hit" ]; then
  n=$(printf '%s\n' "$all" | grep -iF -- "$q" | wc -l | tr -d ' ')
  [ "$n" = "1" ] && hit=$(printf '%s\n' "$all" | grep -iF -- "$q")
fi
[ -n "$hit" ] || { echo "No single shortcut matches: $q" >&2; exit 1; }
/usr/bin/shortcuts run "$hit"
