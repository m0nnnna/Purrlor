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

## The fourth comparison (2027-01-01)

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
