# Audit A: Apple apps, Mail, Communication, Social

Activity Monitor — app:com.apple.ActivityMonitor — load average status, top 4 processes by CPU (click opens app), field finds a process, CPU/Memory/Disk tabs
Airmail — app:it.bloop.airmail2 — field types into Airmail search (cmd+f), New message (mailto:), Open
App Store — app:com.apple.AppStore — field types into App Store search, Updates button (macappstore://showUpdatesPage)
Automator — app:com.apple.Automator — open documents (click raises), New, Open file
Beeper — web:beeper — minimal: Open
Behance — web:behance — field searches projects
Bluesky — web:bluesky — field searches Bluesky; Notifications, Chat, Feeds
Books — app:com.apple.iBooksX — minimal: field types into Books search, Open (no AppleScript)
Bumble — web:bumble — minimal: Open
Calculator — app:com.apple.calculator — field evaluates a numeric expression (sanitised), result rows with history, click copies
Clock — app:com.apple.clock — minimal: status shows today's date/time, Open (Clock has no automation)
Console — app:com.apple.Console — field types into Console search, Open (log streams are not scripted)
Contacts — app:com.apple.AddressBook — status contact count, field searches (types into Contacts search), New Contact, Open
Dictionary — app:com.apple.Dictionary — field defines a word via DCSCopyTextDefinition; last lookups shown as rows, click opens in Dictionary
Discord — app:com.hnc.Discord — field types into quick switcher (cmd+k), DMs via discord://-/channels/@me, Open
Disk Utility — app:com.apple.DiskUtility — mounted volumes with free space (click reveals in Finder, read-only via df), Open
Dribbble — web:dribbble — field searches shots
Element — app:im.riot.app — field types into Element quick switcher (cmd+k), Open
Eventbrite — web:eventbrite — field searches online events
Facebook — web:facebook — field searches Facebook; Messages, Notifications, Marketplace
FaceTime — app:com.apple.FaceTime — field starts a video call to a number/email (Return = call), New link, Open
Fastmail — web:fastmail — field searches mail (app.fastmail.com/mail/search:), Inbox
Finder — app:com.apple.finder — latest Downloads (click opens), field go-to-folder/path, Downloads/Desktop/New window
Flickr — web:flickr — field searches photos; Explore
Font Book — app:com.apple.FontBook — field types into Font Book search, Add fonts (cmd+o), Open
Freeform — app:com.apple.freeform — minimal: New board, Search, Open (no AppleScript)
Gmail — web:gmail — field searches Gmail; buttons Compose, Inbox, Starred
Goodreads — web:goodreads — field searches books; My Books
Google Chat — web:google-chat — minimal: Open Chat
Google Meet — web:google-meet — field joins by meeting code, New meeting (meet.google.com/new)
Google Voice — web:google-voice — Messages and Calls pages
Hacker News — web:hacker-news — front page top stories from the Algolia API (click opens comments), field searches HN; New, Ask, Show
HEY — web:hey — buttons Imbox, The Feed
Hinge — web:hinge — minimal: Open site
iCloud Mail — web:icloud-mail — minimal: Open iCloud Mail
Image Playground — app:com.apple.GenerativePlaygroundApp — field opens the app and types the prompt (never submits), New (cmd+n), Open; app has no AppleScript
Instagram — web:instagram — field opens a profile by username; Direct, Explore
Journal — app:com.apple.journal — minimal: New entry, Open (no AppleScript; entries are private so none listed)
Keynote — app:com.apple.iWork.Keynote — open documents list (click raises), New, Open file
Lemmy — web:lemmy — minimal: instance picker
LINE — app:jp.naver.line.mac — field types into LINE search, Open
LinkedIn — web:linkedin — field searches LinkedIn; Feed, Messaging, Notifications
Loom — app:com.loom.desktop — minimal: Open (no known automation)
Mail — app:com.apple.mail — unread count, latest unread (click opens), search, new message, check mail
Maps — app:com.apple.Maps — field searches Maps (maps:// URL), quick nearby buttons (coffee, food, fuel)
Mastodon — web:mastodon — field opens your instance (type its domain); server picker
Mattermost — app:com.mattermost.desktop — field types into the channel switcher (cmd+k), Open
Meetup — web:meetup — minimal: Open, Find events
Messages — app:com.apple.MobileSMS — honest minimal: new message to a number/email (sms:), open; no unread count (not reliably readable)
Messenger — web:messenger — field opens a chat by username (messenger.com/t/), Open
Microsoft Teams — app:com.microsoft.teams2 — field types into Teams search (cmd+e), Activity/Chat/Calendar shortcuts, Open
Microsoft Teams (classic) — app:com.microsoft.teams — field types into Teams search (cmd+e), Activity/Chat/Calendar shortcuts, Open
Mimestream — app:com.mimestream.Mimestream — field types into Mimestream search (cmd+opt+f), New message (mailto:), Open
Nextdoor — web:nextdoor — minimal: Open
Notes — app:com.apple.Notes — recent notes (click opens), field creates a note, New, search
Numbers — app:com.apple.iWork.Numbers — open documents list (click raises), New, Open file
Outlook — app:com.microsoft.Outlook — field types into Outlook search (cmd+opt+f), New message (mailto:), Open
Outlook (web) — web:outlook-web — buttons Inbox, Compose (deeplink), Calendar; no search URL known
Pages — app:com.apple.iWork.Pages — open documents list (click raises), New, Open file
Passwords — app:com.apple.Passwords — field types into Passwords search, New; never lists or reads credentials
Photo Booth — app:com.apple.PhotoBooth — minimal: Open only (no automation)
Photos — app:com.apple.Photos — field searches the library (types into Photos search), Import, Open
Pinterest — web:pinterest — field searches pins; Home, Notifications
Podcasts — app:com.apple.podcasts — minimal: field types into Podcasts search, Open (no AppleScript)
Preview — app:com.apple.Preview — open documents list (click raises), Open file, Markup toolbar
Product Hunt — web:product-hunt — field searches; Today's launches
Proton Mail — app:ch.protonmail.desktop — minimal: New message (mailto:), Open (no known shortcuts/automation)
QuickTime Player — app:com.apple.QuickTimePlayerX — open windows (click raises), New Screen/Movie/Audio Recording via AppleScript
Quora — web:quora — field searches Quora; Home
Reddit — web:reddit — top of r/popular (click opens), field searches Reddit; Popular, Inbox, Submit
Reminders — app:com.apple.reminders — due today/overdue count + next reminders (click opens), field adds a reminder, New
Rocket.Chat — app:chat.rocket — minimal: Open (no known automation)
Safari — app:com.apple.Safari — front window tabs (click switches), field search-or-URL, New tab
Screenshot — app:com.apple.Screenshot — buttons: region/window/full screen via screencapture CLI saved to Desktop, Open (Screenshot app has no AppleScript)
Script Editor — app:com.apple.ScriptEditor2 — open documents (click raises), New, Open file
Shortcuts — app:com.apple.shortcuts — lists shortcuts via `shortcuts list` (click runs), field runs by name/unique substring, New
Signal — app:org.whispersystems.signal-desktop — field types into Signal search, New conversation, Open (no URL scheme/automation)
Skype — app:com.skype.skype — minimal: Open (no known automation)
Slack — app:com.tinyspeck.slackmacgap — field types into the quick switcher (cmd+k; Return to choose), Threads/DMs/Activity shortcuts, notifications come from the engine
Snapchat — web:snapchat — minimal: Open web Snapchat
Spark — app:com.readdle.SparkMac — field types into Spark search (cmd+f), New message (mailto:), Open
Stocks — app:com.apple.stocks — field opens a ticker via stocks://?symbol=, Open
Strava — web:strava — Dashboard, Training log
Superhuman — web:superhuman — minimal: Open inbox
System Settings — app:com.apple.systempreferences — list of common panes (click opens via x-apple.systempreferences: URL), field searches settings
Telegram — app:ru.keepcoder.Telegram — field shares a message via tg://msg?text= (you pick the chat), Search, Open
Telegram Desktop — app:org.telegram.desktop — field shares a message via tg://msg?text= (you pick the chat), Search, Open
Terminal — app:com.apple.Terminal — open windows (click raises), field runs a command in a new window (Return), New window/tab
TextEdit — app:com.apple.TextEdit — open documents (click raises), field makes a new document with that text, New, Open file
Texts — web:texts — minimal: Open
Threads — web:threads — field searches Threads; Activity
Thunderbird — app:org.mozilla.thunderbird — field types into Thunderbird global search (cmd+k), New message (mailto:), Open
TikTok — web:tiktok — field searches TikTok; Explore, Following, Messages
Tinder — web:tinder — minimal: Open, Messages
Tumblr — web:tumblr — field searches Tumblr; Dashboard
Tuta — web:tuta — minimal: Open Tuta
TV — app:com.apple.TV — minimal: field types into TV search, Open (no AppleScript)
Twilio — web:twilio — Console, Messaging logs
Viber — app:com.viber.osx — field types into Viber search, Open
Voice Memos — app:com.apple.VoiceMemos — field searches recordings, New recording (cmd+n), Open
Webex — app:Cisco-Systems.Spark — minimal: Open (no known automation)
WeChat — app:com.tencent.xinWeChat — field types into WeChat search, Open
WhatsApp — app:net.whatsapp.WhatsApp — field shares a message via whatsapp://send?text= (you pick the chat), New chat, Search, Open
Whereby — web:whereby — field opens a room by name (whereby.com/<room>), Open
X — web:x — field searches X; Home, Notifications, Messages, Post
Yahoo Mail — web:yahoo-mail — field searches mail; Inbox button
Yelp — web:yelp — field searches businesses
Zoom — app:us.zoom.xos — field joins a meeting by ID (zoommtg:// URL), New meeting (ctrl+cmd+v), Open
Zulip — app:org.zulip.zulip-electron — minimal: Open (no known automation)

Skipped (generic engine features only, no automation worth a pack): Weather, Home, Find My (no AppleScript, no URL scheme, nothing safe to read). Calendar and Music are built-ins.
