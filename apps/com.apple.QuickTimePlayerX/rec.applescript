on run argv
	set kind to item 1 of argv
	tell application "QuickTime Player"
		activate
		if kind is "screen" then
			new screen recording
		else if kind is "movie" then
			new movie recording
		else
			new audio recording
		end if
	end tell
end run
