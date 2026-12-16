#!/bin/sh
f="$HOME/Desktop/Screenshot $(date '+%Y-%m-%d at %H.%M.%S').png"
case "$1" in
  region) /usr/sbin/screencapture -i "$f" ;;
  window) /usr/sbin/screencapture -iw "$f" ;;
  *) /usr/sbin/screencapture "$f" ;;
esac
