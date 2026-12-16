on run argv
	tell application "Reminders"
		activate
		show reminder id (item 1 of argv)
	end tell
end run
