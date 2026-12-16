#!/bin/sh
# Starts (or resumes) a Parallels VM by uuid.
[ -n "$1" ] || exit 0
export PATH=/usr/local/bin:/opt/homebrew/bin:$PATH
exec prlctl start "$1"
