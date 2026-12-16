on run argv
	tell application "Safari"
		activate
		set current tab of front window to tab ((item 1 of argv) as integer) of front window
	end tell
end run
