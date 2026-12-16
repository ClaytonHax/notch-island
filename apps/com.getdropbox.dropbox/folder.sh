#!/bin/sh
for d in "$HOME/Dropbox" "$HOME"/Library/CloudStorage/Dropbox*; do
  [ -d "$d" ] && exec open "$d"
done
echo "Dropbox folder not found" >&2
exit 1
