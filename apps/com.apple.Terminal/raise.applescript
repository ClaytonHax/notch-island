on run argv
	tell application "Terminal"
		activate
		set index of (first window whose id is ((item 1 of argv) as integer)) to 1
	end tell
end run
