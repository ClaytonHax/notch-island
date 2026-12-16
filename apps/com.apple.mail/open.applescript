on run argv
	set mid to (item 1 of argv) as integer
	tell application "Mail"
		set m to first message of inbox whose id is mid
		open m
		activate
	end tell
end run
