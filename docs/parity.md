# What the old Purrlor has and the new one doesn't yet

The new Purrlor (`crates/`) doesn't replace the old one while anything is left open here (decided 2026-12-31).
Tick a line in the commit that builds it. Each needs its tests, its place in `docs/protocol.md`, and, where the old
app keeps data for it, its import (`docs/importing.md`).

## Spaces
- [x] Calendar: events, who is going, month view, `.ics` files, announcing in a channel, a reminder 15 minutes before
- [x] Watch parties: an event with something to play, its start reminder, countdown and "Join now"
- [x] News page, shown once to everyone after it changes, with its own permission
- [x] NSFW channels: a tag in the list, and a warning the first time
- [x] Dragging channels and categories, and one's own order of Spaces on the rail
- [x] Finding public Spaces on other servers
- [x] Welcome guide for a new account, and opening it again

## Chat
- [x] Reminders for messages, and a page that lists them
- [x] Edit history
- [x] Colours in code blocks
- [x] Swipe to reply on a phone
- [x] Slash commands: `/me`, `/shrug`, `/nick`, `/topic`, `/invite`, `/kick`, `/ban`, `/unban`, `/leave`, `/spoiler`
- [x] Stickers
- [x] Choosing from every emoji, with search, and the ones used lately
- [x] Emotes for the whole server, which its moderators can hide
- [x] `!bug` reports to the admins, by project, open or resolved
- [x] One's own word for "typing"

## Notifications
- [x] Keywords
- [x] Separate switches for likes, comments and follows
- [x] Telling someone they were followed
- [x] Message sounds: nine styles, for sent and incoming, with their own volume
- [x] The ticker along the bottom
- [x] An answer tells whoever it answers, and mentions in channels are on the Notifications page
- [x] Muting one post

## People and pages
- [x] Followers, and whom someone follows
- [x] Posts one has liked
- [x] Badges: coloured pills that admins give and people arrange
- [x] Commissions on a page: offers, requests, and hearing of them
- [x] Lists of videos on a page
- [x] Tagging people in pictures
- [x] A link to one picture, song or kind of commission on a page

## Calls
- [x] Watch Together and Listen Together
- [x] Mic test
- [x] Switches for noise suppression, echo cancellation and automatic volume, and one volume for everyone
- [x] Keys for mute and deafen in the browser
- [x] A shared screen in a window of its own

## Look
- [x] One's own CSS, with the old themes to start from
- [x] Less drawing for weak machines
- [x] IRC mode
- [x] A background for the feed
- [x] The clock above the members

## Visitors and new people
- [x] Pages of streams and videos for people who aren't signed in, and how many are online
- [x] Trying it without an account (the tour with made-up data)

## Running a server
- [x] Signing up with a confirmed email address
- [x] Sign-up codes
- [x] `purrlor media move`: uploads on another folder or disk
- [x] `purrlor streams`: which there are, ending, deleting and exporting one
- [x] `purrlor takedown`: a file that nobody is given any more, whoever uses it
- [x] `purrlor errors` and `purrlor metrics`
- [x] Bug reports, badges and the server's emotes in Server admin

## Other programs
- [x] The terminal app

## Different on purpose
- Checking devices with emoji: DMs use MLS, with a recovery key (`docs/protocol.md`).
- Encrypted channels: only DMs are end-to-end encrypted.
- Names of people have at most 50 letters, since they stand beside everything one writes. Longer ones are cut when they are brought over.

- Picking someone after an `@` writes the name of their account into the box, which nobody else has. Once sent it shows what they are
  called. Typing what they are called works too.
- Comments open on the post's page and not inside the feed: it is there at once, going back leads to the same place in the feed, and
  long threads have room. The feed stays one that loads fast.
- "Put it on WATCH too" is off until someone turns it on, and then stays on. A post and its video are one thing here, with the same
  likes and comments, and one on WATCH opens its own page, while any other plays in the feed. So it takes one video a post.
- Who is called like someone else is shown as `Luna (@mochi)`, also when only capitals, spaces or hidden letters differ.
- The list of one's devices shows no IP addresses: the server doesn't keep them, so nobody who gets hold of it learns
  where people were. It shows the device, when it was last used and when it signed in.
- A DM between two can't be left, only taken off one's own list: what the other one wrote and reads stays as it is, and
  it comes back when either writes.
- An invitation by name is under Notifications, with Accept and Decline, rather than a list of invitations of its own.

## In neither
Searching in DMs (the old app's search asks the server, which can't read them), calls in DMs, and approving followers.

## Found when checking again (2027-01-01)

The old app's code was gone through once more, screen by screen. What the list above had missed:

- [x] A colour for one's name, in chats and beside posts, here and on other servers
- [x] Naming one's devices
- [x] N writes a new post from anywhere
- [x] How link previews show for oneself: with players, cards only, or plain links
- [x] Previews of links in DMs, for whoever turns them on
- [x] Music: repeat, shuffle, what is next, volume, and the keys and lock screen of the device
- [x] The installed web app: a count on its icon, sharing things into it, and a button that installs it
- [x] The feed without a connection
- [x] The desktop app: zoom, spelling, a menu on right click, media keys, and being away by the computer's own clock
- [x] Servers that follow releases or the newest version, and download images that are already built

## The third comparison (2027-01-01)

### Chats and calls

- [x] Long messages are folded, with "Show more"
- [x] Looking closer at a picture: wheel, double click or tap, dragging, two fingers
- [x] Who in a call is muted or deafened, for everyone who sees who is in it
- [x] A volume of its own for a shared screen's sound
- [x] What links will show, before sending, and sending without it
- [x] How far others have read, also in Spaces of more than 200 people
- [x] A picture for a channel
- [x] Threads in DMs
- [x] Polls in DMs. The server sees which numbers people vote for, not what they stand for
- [x] Covering a single picture or video as a spoiler, in channels and DMs

### Live streams, profiles and their pages

- [x] Only the sound of a live stream, to save data
- [x] Sharing a stream: its link, other sites, and a post in one's feed with one press
- [x] The chat of a stream as a text file, for who streamed it
- [x] While live from the browser: another screen, the screen's sound on and off, how the picture goes, for how long, and who watches
- [x] On a profile, that someone is live: beside their name, and the stream on top of every tab
- [x] Copying or sharing the link to a profile and a stream, also in the installed apps (posts and videos had it)
- [x] The look of someone else's page for one's own
- [x] A draft of one's page that saves itself, and taking the page down without losing it
- [x] An emote on a link button, and a line made of emotes
- [x] Telling someone that an admin has hidden their page
- [x] Old links to one song, picture, video or commission, which lead to that thing

A background that stays where it is while scrolling is how every picture behind a page is here. Links to a live stream of the
old app lead to the person's page, since live streams don't come along.

### Posts, Spaces and servers

- [x] Videos and posts that only people who are signed in can see, here and on other servers
- [x] A content warning in one's own words on a post, shown in its place until someone opens it
- [x] Following a public Space without joining it. Different on purpose: a Space shows its posts to others only once its
  managers say so (imported ones that did, do), only those written from then on, and turning it off takes back all of them.
  Only the posts of such a Space's own server's people show on servers that nobody is in it from
- [x] Everyone who wrote in a comment's thread hears of the next one, up to 50
- [x] People who look after the shared emotes without being admins, and removing all of one person's at once
- [x] A server that reaches the internet only through a proxy (`PURRLOR_PROXY`). Mail doesn't go through it, as before

## The fourth comparison (2027-01-01)

### Posts, comments and notifications

- [x] Headings, numbered lists and lines across in posts and comments
- [x] Reposting a comment, also with words of one's own, and taking that back, with its count, here and between servers
- [x] While writing a post: what its links will show, and sending it without that
- [x] Notifications: only the mentions, one line for several likes, reposts or new followers ("Ann and 5 others"), also along the bottom, and
  "quoted your post", which leads to what was said
- [x] The pictures of a profile as tiles, which open the post
- [x] Beside the feed: the posts of each Space, with a mark where there are new ones; and in a Space's posts, only one's own
- [x] Looking for posts and videos while typing, with how many there are, and only among those one follows; what is trending also in
  Following; a button for the newest
- [x] Pressing the words of a post opens it
- [x] Mentions and the people in a picture are offered from all of one's Spaces, by the names they go by
- [x] Videos in posts begin again when they are over, stop when they are off the screen, and can be downloaded
- [x] Writing a post on one's own profile
- [x] A video goes on WATCH too without being given a title, and the choice is kept for the next one

### Pages, music, stories and going live

- [x] Songs, albums, pictures, links, friends, Spaces, lists of videos and commissions in the order one likes: by buttons, by
  Alt and the arrow keys, or by dragging; a song or a picture also goes into another album
- [x] A stream from the browser shows a picture of itself on cards and in link previews, a new one every minute, until one is chosen
- [x] Going live starts with the microphone off, and it can be turned on at any time
- [x] Only the pictures of an album that have a certain tag
- [x] A link to a whole album of music or pictures, also where old links to albums lead
- [x] How long an album is, one button that plays it, and a song that pauses when it is pressed again
- [x] "Fix it" for colours that are hard to read, and the guestbook's count of letters and time until the next
- [x] A chosen video shows before it is a story, and a video on WATCH is called what its file is called
- [x] The card of a call on Home joins it, and says that a screen is shared; so does the list of who is in a call
- [x] As many links, albums and videos in lists on a page as the old app took, texts with all their marks, and songs in AAC or WebM

### Visitors, and running a server

- [x] A relay for calls from networks that let only websites through, off unless asked for (`docs/server.md`, "Strict networks"). The old one's
  way over TLS never worked: LiveKit tells everyone port 443, whatever port it was given
- [x] No previews of links for the whole server: Server admin, or `PURRLOR_LINK_PREVIEWS=off`
- [x] Keeping someone's page from visitors while their posts stay public: Server admin, People, or `purrlor pages off`
- [x] How many videos one person can have and how long a stream may go on: Server admin, or `.env`. How much visitors from one address may ask for: `.env`
- [x] The newest public posts beside the sign-in form, and a link to all of them. They are fetched once the form is there
- [x] Lists of videos on a page for visitors, with those that are for everyone
- [x] Visitors are told how many mature pictures of a page they don't see
- [x] What the old app kept in the browser comes along: `docs/importing.md`, "What was kept in the browser"
- [x] The list of members stays hidden on a device where it was hidden
- [x] Notifications go on in a browser that had them
- [x] `purrlor doctor` says what may be wrong, and not only that something is. Alerts tell of a part that crashed and runs again, and keep
  quiet while it is stopped on purpose
- [x] Looking at the password one types for a new account, in place of typing it twice
- [x] The name of whose page it is in the tab's title, for visitors too

**Different on purpose.** `purrlor reports`, `bugs` and `badges` aren't there: all three are under Server admin, which works on a phone too.
Pushes say what the old ones did, and lead to the message itself. What one address may ask of the public pages is the same as it was.

### What the move from the old app loses

- [x] The picture of a channel and the one behind the feeds: the importer looked them up and had never fetched them. It now notices if that happens
- [x] A refusal of the old server stops the import, rather than passing for "nothing there"
- [x] What people said whom the reader of a room blocks
- [x] How much each person hears of each Space and channel, also where they never chose, or left the channel
- [x] Reports to the admins of the server
- [x] Status texts and nicknames of up to 256 characters, as there
- [x] People who were invited to a private channel; what bugs can be reported of; old settings by name
- [x] Texts look as they did: `\`, `__`, code in the middle of a line, "@Moderators", emotes that a webhook wrote by name
- [x] Emotes in the words of a page, which everyone who sees the page sees
- [x] Reactions, threads and votes in what people bring along themselves
- [x] Everything that is left out or cut is counted, with why

Different on purpose: whoever left a channel still sees it here, but hears nothing of it.

### Names and writing

- [x] Everyone goes by the name on their profile, or their nickname in a Space: in chats, DMs and their titles, lists, calls, polls,
      notifications, search, and the terminal app. It changes everywhere at once, is there offline, and two of a name are told apart
- [x] Suggestions at the cursor and not only at the end, chosen with the arrow keys; Escape closes them and keeps the reply
- [x] Ordinary emoji by name after a `:`, such as `:smi`
- [x] Suggestions by any part of a name, and by any of a person's names
- [x] Typing `@Luna Cat` in full mentions them
- [x] Anyone may mention a role, and `@room` and `@everynyan` mean everyone

### Calls, chats and Spaces

- [x] Every message is heard of unless someone chooses less: for a Space, a channel, or everywhere
- [x] A sound when someone comes into the call one is in or leaves it, and when one is connected or cut off
- [x] How loud each person is, beside them in the call, and the computer's own sound chosen when sharing a screen
- [x] A test sound for the speakers
- [x] A shared screen in a window of its own in the Linux app too. The web view of the Windows app opens none
- [x] Saving a video or a sound, also from a DM and in the installed apps
- [x] Videos and sounds pause once they are scrolled away
- [x] Taking a DM between two off one's list
- [x] Inviting someone by name, here or on another server, who accepts or declines
- [x] Emotes: searching them, each under where it comes from, and names with capitals, `+` and `-`
- [x] Code on one line between three backticks
- [x] A channel opens where one left it
- [x] Who reacted, with their pictures and a way to their profiles
- [x] The whole date of a message when the mouse is on its time
- [x] How many messages are pinned
- [x] What a Space is about and how many are in it, above its channels; both that and who may join asked when making one
- [x] Exploring Spaces server by server, and more than the first page
- [x] Folding a group in the list of members
- [x] The files one sent in DMs, with the messages one takes along
- [x] The list of messages stays where one scrolls it with the keyboard, the scrollbar or a finger
