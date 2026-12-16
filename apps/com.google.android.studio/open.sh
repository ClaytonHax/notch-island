#!/bin/sh
# Open a folder / project / workspace in Android Studio (path passed as $1).
[ -n "$1" ] || exit 1
exec open -b com.google.android.studio "$1"
