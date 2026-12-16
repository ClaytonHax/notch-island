-- Starts an Amphetamine session of N minutes (display may still sleep).
on run argv
	set mins to (item 1 of argv) as integer
	tell application "Amphetamine"
		start new session with options {duration:mins, interval:minutes, displaySleepAllowed:true}
	end tell
end run
