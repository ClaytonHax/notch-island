#!/bin/sh
# Open the OneDrive sync folder (new location first, then the legacy one).
for d in "$HOME"/Library/CloudStorage/OneDrive* "$HOME/OneDrive"; do
  [ -d "$d" ] && exec open "$d"
done
echo "OneDrive folder not found" >&2
exit 1
