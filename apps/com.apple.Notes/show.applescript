on run argv
	set nid to item 1 of argv
	tell application "Notes"
		activate
		show note id nid
	end tell
end run
