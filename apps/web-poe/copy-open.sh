#!/bin/sh
# Copies the typed text to the clipboard and opens the site. The site has no prefill URL, so paste with Cmd+V.
printf %s "$1" | pbcopy
exec open "$2"
