on run argv
	set t to item 1 of argv
	tell application "Notes"
		make new note with properties {body:"<div>" & t & "</div>"}
	end tell
end run
