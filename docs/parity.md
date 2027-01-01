# What the old Purrlor has and the new one doesn't yet

The new Purrlor (`crates/`) doesn't replace the old one while anything is left open here (decided 2026-12-31).
Tick a line in the commit that builds it. Each needs its tests, its place in `docs/protocol.md`, and, where the old
app keeps data for it, its import (`docs/importing.md`).

## Spaces
- [x] Calendar: events, who is going, month view, `.ics` files, announcing in a channel, a reminder 15 minutes before
- [ ] Watch parties: an event with something to play, its start reminder, countdown and "Join now"
- [x] News page, shown once to everyone after it changes, with its own permission
- [x] NSFW channels: a tag in the list, and a warning the first time
- [x] Dragging channels and categories, and one's own order of Spaces on the rail
- [x] Finding public Spaces on other servers
- [ ] Welcome guide for a new account, and opening it again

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
- [ ] A link to one picture, song or kind of commission on a page

## Calls
- [ ] Watch Together and Listen Together
- [ ] Mic test
- [ ] Switches for noise suppression, echo cancellation and automatic volume, and one volume for everyone
- [ ] Keys for mute and deafen in the browser
- [ ] A shared screen in a window of its own

## Look
- [ ] One's own CSS, with the old themes to start from
- [ ] Less drawing for weak machines
- [ ] IRC mode
- [ ] A background for the feed
- [ ] The clock above the members

## Visitors and new people
- [ ] Pages of streams and videos for people who aren't signed in, and how many are online
- [ ] Trying it without an account (the tour with made-up data)

## Running a server
- [ ] Signing up with a confirmed email address
- [ ] `purrlor errors` and `purrlor metrics`
- [x] Bug reports, badges and the server's emotes in Server admin

## Other programs
- [ ] The terminal app

## Different on purpose
- Checking devices with emoji: DMs use MLS, with a recovery key (`docs/protocol.md`).
- Encrypted channels: only DMs are end-to-end encrypted.
