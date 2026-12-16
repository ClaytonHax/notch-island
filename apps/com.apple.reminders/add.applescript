on run argv
	tell application "Reminders"
		make new reminder with properties {name:(item 1 of argv)}
	end tell
end run
