//! Every frame survives the wire, and things added by a later version don't break this one.
use std::collections::BTreeMap;

use ciborium::{Value, cbor};
use purrlor_protocol::*;

fn id(n: u128) -> Id {
    Id(uuid::Uuid::from_u128(n))
}

fn message() -> Message {
    Message { hook: Some(Box::new(Hook { id: id(5), name: "GitHub".into(), icon: Some("purr.example/x".into()) })), id: id(9), n: 5, changed: 6, at: 7, by: "@mochi:purr.example".into(), text: "hi".into(), reply: Some(id(8)), edited: true, thread: None, marks: Default::default(), deleted: false, files: vec![a_file()], mentions: Mentions { people: vec!["@tom:purr.example".into()], roles: vec![id(6)], everyone: true }, embeds: vec![an_embed()], secret: Some(secret()) }
}

fn bytes() -> ByteBuf {
    ByteBuf::from(vec![0, 1, 255])
}

fn device() -> Device {
    Device { account: id(4), session: id(5), key: bytes(), identity: bytes(), signed: bytes() }
}

fn keys() -> AccountKeys {
    AccountKeys { account: id(4), identity: bytes(), archive: bytes(), signed: bytes() }
}

fn starts() -> Starts {
    Starts { welcome: bytes(), sessions: vec![id(5)] }
}

fn secret() -> Box<Secret> {
    let mls = Mls { group: 2, message: bytes(), starts: Some(starts()) };
    Box::new(Secret { body: bytes(), seals: vec![Seal { account: id(4), to: bytes(), sealed: bytes() }], mls: Some(mls), from: device(), signed: bytes() })
}

fn a_file() -> File {
    File { media: format!("purr.example/{}", "ab".repeat(32)), name: "cat.png".into(), kind: "image/png".into(), size: 5, width: 2, height: 3, blur: "x".into(), key: Some(bytes()), voice: Some(Voice { length: 2500, wave: bytes() }), spoiler: true, people: vec![Tagged { name: "@luna:purr.example".into(), x: 5000, y: 10_000 }] }
}

fn an_embed() -> Embed {
    Embed { url: "https://a.example".into(), kind: EmbedKind::Player, title: "t".into(), image: Some(a_file()), player: Some(Player { provider: "vimeo".into(), id: "1".into() }), published: Some(3), sensitive: true, ..Default::default() }
}

fn rule() -> Rule {
    Rule { role: id(6), allow: [Permission::ChannelSee].into(), deny: [Permission::MessageSend].into() }
}

fn a_channel() -> Channel {
    Channel { id: id(2), name: "general".into(), kind: Kind::Voice, parent: Some(id(7)), position: 3, topic: "cats".into(), slowmode: 5, nsfw: true, no_players: true, icon: None, rules: vec![rule()] }
}

fn a_space() -> Space {
    Space { id: id(1), name: "Cats".into(), description: "Meow".into(), owner: id(4), public: true, open: true, dm: Some(Dm { pair: true, people: vec![Account { id: id(4), name: "@mochi:purr.example".into() }] }), server: Some("other.example".into()), icon: Some("other.example/picture".into()), news: 7 }
}

fn a_role() -> Role {
    Role { id: id(6), name: "Helper".into(), color: "#7fb2ff".into(), position: 1, can: [Permission::MessagePin, Permission::Admin].into() }
}

fn in_call() -> InCall {
    InCall { channel: id(2), account: id(4), name: "@mochi:purr.example".into(), muted: true, deaf: false, screen: false }
}

fn a_member() -> Member {
    Member { account: id(4), name: "@mochi:purr.example".into(), roles: vec![id(6)], timeout: 9, muted: false, nick: String::new() }
}

fn a_person() -> Person {
    Person { account: id(4), name: "@mochi:purr.example".into(), display: "Mochi".into(), avatar: Some(a_file().media), color: Some("#ff8fab".into()) }
}

fn a_video() -> Video {
    Video { title: "A nap".into(), duration: 90, thumbnail: File { key: None, ..a_file() }, views: 12 }
}

fn a_stream(live: bool) -> Stream {
    let now = StreamNow { live, away: false, viewers: if live { 3 } else { 0 } };
    Stream { id: id(40), n: 5, at: 7, by: a_person(), title: "Naps".into(), cover: Some(a_file()), now, replay: (!live).then_some(60), seconds: (!live).then_some(3600) }
}

fn a_line() -> Line {
    Line { id: id(42), n: 5, changed: 5, at: 7, by: a_person(), text: "purr".into(), deleted: false }
}

fn a_story() -> Story {
    Story { id: id(30), at: 7, text: "purr".into(), file: Some(File { key: None, ..a_file() }), seen: true, seconds: 100 }
}

fn a_post() -> Post {
    let original = Post { pinned: true, muted: true, id: id(20), n: 4, at: 7, by: a_person(), audience: Audience::Public, open: None, text: "meow".into(), edited: false, files: vec![], embeds: vec![], mentions: vec![], likes: 0, comments: 0, reposts: 1, liked: false, reposted: None, repost: false, original: None, remark: Some(Box::new(Remark { post: id(20), to: a_person(), audience: Audience::Public, open: true, comment: a_comment() })), video: None, nsfw: false, nsfw_forced: false, nsfw_own: false, warning: String::new(), hidden: false };
    Post { id: id(21), n: 5, audience: Audience::Space(id(1)), open: Some(Box::new(InSpace { id: id(1), name: "Cats".into() })), edited: true, files: vec![a_file()], embeds: vec![an_embed()], mentions: vec!["@tom:purr.example".into()], likes: 3, comments: 2, liked: true, reposted: Some(id(22)), repost: true, original: Some(Box::new(original.clone())), video: Some(Box::new(a_video())), nsfw: true, nsfw_forced: true, nsfw_own: true, warning: "spiders".into(), hidden: true, ..original }
}

fn a_comment() -> Comment {
    Comment { likes: 2, liked: true, reposts: 1, reposted: Some(id(25)), id: id(23), n: 2, at: 7, by: a_person(), text: "purr".into(), edited: true, reply: Some(Answered { comment: id(24), by: a_person() }), files: vec![a_file()], mentions: vec!["@tom:purr.example".into()], nsfw: true, nsfw_forced: true, nsfw_own: true }
}

fn a_style() -> PageStyle {
    PageStyle { back: "#112233".into(), background: Background::Picture { file: File { key: None, ..a_file() }, fit: Fit::Tile }, heading: Font::Pixel, corners: 9, border: Border::Glow, effect: Effect::Hearts, ..PageStyle::default() }
}

fn a_page() -> Page {
    let a_file = || File { key: None, ..a_file() };
    Page(vec![
        PageBlock::Text { title: "Me".into(), side: Side::Right, text: "A cat".into() },
        PageBlock::Links { title: "Mine".into(), side: Side::Left, links: vec![PageLink { title: "Naps".into(), url: "https://a.example".into(), color: "#7fb2ff".into(), emote: Some(a_file()) }] },
        PageBlock::Picture { side: Side::Left, file: a_file(), caption: "Me".into(), link: "https://a.example".into() },
        PageBlock::Gallery { title: "Art".into(), side: Side::Left, albums: vec![Album { title: "Paws".into(), about: "All mine".into(), pieces: vec![Piece { file: a_file(), title: "One".into(), about: "First".into(), tags: vec!["paw".into()], mature: true }] }] },
        PageBlock::Song { title: "Now".into(), side: Side::Right, url: "https://youtu.be/dQw4w9WgXcQ".into(), player: Some(Player { provider: "youtube".into(), id: "dQw4w9WgXcQ".into() }) },
        PageBlock::Music { title: "Songs".into(), side: Side::Right, records: vec![Record { title: "Purrs".into(), year: Some(2026), about: "Loud".into(), cover: Some(a_file()), tracks: vec![Track { file: a_file(), title: "Purr".into(), artist: "Me".into(), seconds: 60 }] }] },
        PageBlock::Friends { title: "Top 8".into(), side: Side::Right, people: vec![a_person()] },
        PageBlock::Spaces { title: "Places".into(), side: Side::Left, spaces: vec![PageSpace { space: Id::new(), name: "Cats".into(), server: Some("a.example".into()) }] },
        PageBlock::Guestbook { title: "Say hi".into(), side: Side::Right, followed: true, wait: 60, words: vec!["dog".into()] },
        PageBlock::Videos { title: "Films".into(), side: Side::Right, lists: vec![VideoList { title: "Naps".into(), posts: vec![id(21)] }] },
        PageBlock::Commissions {
            title: "Art".into(), side: Side::Right, taking: Taking::Open, note: "Two at a time".into(), stages: vec!["Sketch".into()],
            offers: vec![Offer { name: "Icon".into(), price: "from 20".into(), about: "A head".into(), example: Some(a_file()), places: 3, free: 1 }],
            jobs: vec![Commission { id: id(50), title: "For Luna".into(), stage: 0, client: Some(a_person()), agreed: true }],
        },
        PageBlock::Divider { side: Side::Right, stroke: Stroke::Emotes, emote: Some(a_file()) },
    ])
}

fn files() -> Addresses {
    Addresses { addresses: vec![Address { media: a_file().media, query: "a=1".into() }], seconds: 5 }
}

fn same<T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug>(frame: T) {
    assert_eq!(decode::<T>(&encode(&frame)).expect("CBOR reads back"), frame);
    let json = serde_json::to_string(&frame).expect("JSON writes");
    assert_eq!(serde_json::from_str::<T>(&json).expect("JSON reads back"), frame, "{json}");
}

#[test]
fn every_frame_reads_back() {
    let (space, channel, message_id) = (id(1), id(2), id(3));
    let logs = BTreeMap::from([(LogId::Account(id(4)), Position { epoch: 1, n: 2 }), (LogId::Space(space), Position { epoch: 1, n: 9 })]);
    same(FromApp::Hello { protocol: 1, app: "test".into(), token: Some("t".into()), features: vec![], logs });
    same(FromApp::Open { id: 1, space, channel, have: 4 });
    same(FromApp::Close { channel });
    same(FromApp::History { id: 2, space, channel, before: 50, after: None, around: None });
    same(FromApp::History { id: 2, space, channel, before: 0, after: Some(3), around: Some(4) });
    for action in [
        Action::SpaceCreate { space, name: "Cats".into() },
        Action::SpaceChange { space, name: None, description: Some("Meow".into()), public: Some(true), icon: None },
        Action::WebhookCreate { space, channel: id(2), webhook: id(5), name: "GitHub".into(), icon: None, token: bytes() }, Action::WebhookChange { space, channel: id(2), webhook: id(5), name: None, icon: Some(String::new()) }, Action::WebhookDelete { space, channel: id(2), webhook: id(5) },
        Action::MessageSave { space, channel: id(2), message: id(9), saved: true },
        Action::EventCreate { space, event: id(30), plan: Box::new(a_plan()), tell: Some(id(2)) },
        Action::EventChange { space, event: id(30), plan: Box::new(Plan { title: "Nap".into(), start: 5, ..Plan::default() }) },
        Action::EventDelete { space, event: id(30) },
        Action::EventAnswer { space, event: id(30), coming: Some(Coming::Interested) },
        Action::EventAnswer { space, event: id(30), coming: None },
        Action::ReminderSet(a_reminder()),
        Action::ReminderDrop { message: id(9) },
        Action::SpaceGive { space, account: id(4) },
        Action::SpaceDelete { space },
        Action::SpaceJoin { space, invite: Some(id(5)), server: None },
        Action::SpaceLeave { space },
        Action::ChannelCreate { space, channel, name: "general".into(), kind: Kind::Text, parent: None, rules: vec![rule()] },
        Action::ChannelChange { space, channel, name: Some("cats".into()), topic: None, slowmode: Some(3), nsfw: None, no_players: None, icon: None },
        Action::ChannelMove { space, channel, parent: Some(id(7)), after: None },
        Action::ChannelRole { space, channel, role: id(6), allow: [Permission::ChannelSee].into(), deny: Permissions::default(), clear: Permissions::default() },
        Action::ChannelDelete { space, channel },
        Action::RoleCreate { space, role: id(6), name: "Helper".into(), color: String::new(), can: Permissions::default() },
        Action::RoleChange { space, role: id(6), name: None, color: None, add: [Permission::MemberKick].into(), remove: Permissions::default() },
        Action::RoleOrder { space, roles: vec![id(6)] },
        Action::RoleDelete { space, role: id(6) },
        Action::MemberRole { space, account: id(4), role: id(6), has: true },
        Action::MemberTimeout { space, account: id(4), minutes: 5, reason: "hissing".into() },
        Action::MemberKick { space, account: id(4), reason: String::new() },
        Action::MemberBan { space, account: id(4), reason: String::new() },
        Action::MemberUnban { space, account: id(4) },
        Action::InviteCreate { space, invite: id(5), uses: Some(1), hours: None },
        Action::InviteDelete { space, invite: id(5) },
        Action::MemberInvite { space, invite: id(5), name: "@luna:other.example".into() },
        Action::InviteDrop { invite: id(5) },
        Action::MessageSend { space, channel, message: message_id, text: "hi".into(), reply: None, thread: None, poll: None, files: vec![a_file()], secret: Some(secret()), nsfw: true },
        Action::MessageUnembed { space, channel, message: message_id, url: "https://a.example".into() },
        Action::EmoteAdd { space, emote: id(8), name: "blep".into(), media: a_file().media, used: Used::Both },
        Action::EmoteRename { space, emote: id(8), name: "blop".into(), used: Some(Used::Sticker) },
        Action::EmoteDelete { space, emote: id(8) },
        Action::EmoteShare { emote: id(8), name: "blep".into(), media: a_file().media, used: Used::Emote },
        Action::EmoteUnshare { emote: id(8) },
        Action::BadgesWear { badges: vec![id(9)] },
        Action::BugReport { report: id(7), space: Some(space), project: "purrlor".into(), text: "It broke".into(), app: "browser, 3.0.0".into() },
        Action::MessageEdit { space, channel, message: message_id, text: "hi".into(), secret: None },
        Action::MessageDelete { space, channel, message: message_id },
        Action::Read { space, channel, n: 3 },
        Action::NotifyLevel { space, channel: None, level: Some(Level::All) },
        Action::SecuritySeen { n: 3 },
        Action::DmStart { space, channel, people: vec![id(4)] },
        Action::DmAdd { space, people: vec![id(4)] },
        Action::KeysCreate { keys: keys() },
        Action::KeysDevice { device: device(), packages: vec![bytes()], last: Some(bytes()) },
        Action::KeysAsk { key: bytes() },
        Action::KeysGive { session: id(5), sealed: bytes() },
        Action::KeysGot { recovered: true },
        Action::OldKeep { id: id(3), sealed: bytes(), files: vec!["purr.example/abc".into()] },
        Action::OldDrop {},
        Action::VoiceMute { space, account: id(4), muted: true },
        Action::CommentRepost { post: id(21), of: id(20), comment: id(22), audience: Audience::Space(space), text: "meow".into(), files: vec![a_file()], nsfw: false, warning: String::new() },
        Action::PostCreate { post: id(21), audience: Audience::Space(space), text: "meow".into(), files: vec![a_file()], repost: Some(id(20)), video: None, nsfw: false, warning: String::new() },
        Action::PostCreate { post: id(21), audience: Audience::Public, text: String::new(), files: vec![a_file()], repost: None, video: Some(Box::new(a_video())), nsfw: false, warning: String::new() },
        Action::PostEdit { post: id(21), text: "mew".into(), video: None },
        Action::PostWarning { post: id(21), text: "spiders".into() },
        Action::NsfwMark { about: Reported::Post { post: id(21) }, nsfw: true },
        Action::NsfwMark { about: Reported::Message { space, channel, message: message_id }, nsfw: false },
        Action::NsfwMine { id: id(21), nsfw: true },
        Action::PostHide { post: id(21), hidden: true },
        Action::PostEdit { post: id(21), text: "mew".into(), video: Some(Box::new(VideoChange { title: Some("Naps".into()), thumbnail: Some(a_file()) })) },
        Action::PostView { post: id(21) },
        Action::StoryCreate { story: id(30), text: "purr".into(), file: Some(Box::new(a_file())) },
        Action::StoryCreate { story: id(30), text: "purr".into(), file: None },
        Action::StoryDelete { story: id(30) },
        Action::StorySeen { story: id(30) },
        Action::StreamSet { stream: Some(id(40)), title: Some("Naps".into()), cover: Some(a_file().media) },
        Action::StreamSet { stream: None, title: None, cover: Some(String::new()) },
        Action::StreamKey { key: id(41) },
        Action::StreamReady {},
        Action::StreamEnd { stream: id(40) },
        Action::StreamDelete { stream: id(40) },
        Action::StreamSay { stream: id(40), line: id(42), text: "purr".into() },
        Action::StreamUnsay { stream: id(40), line: id(42) },
        Action::StreamMute { stream: id(40), account: id(4), minutes: Some(5) },
        Action::StreamMute { stream: id(40), account: id(4), minutes: None },
        Action::StreamUnmute { streamer: id(3), account: id(4) },
        Action::PostAudience { post: id(21), audience: Audience::OnlyMe },
        Action::PostDelete { post: id(21) },
        Action::PostUnembed { post: id(21), url: "https://a.example".into() },
        Action::PostLike { post: id(21), liked: true },
        Action::CommentLike { post: id(21), comment: id(23), liked: true },
        Action::PostPin { post: id(21), pinned: true },
        Action::PostMute { post: id(21), muted: true },
        Action::HearingSet { hearing: Hearing { likes: false, comments: true, follows: true, words: vec!["cat*".into()] } },
        Action::FeedPicture { picture: Some(FeedPicture { media: format!("purr.example/{}", "ab".repeat(32)), dim: 60 }) },
        Action::CommentCreate { post: id(21), comment: id(23), text: "purr".into(), reply: Some(id(24)), files: vec![a_file()] },
        Action::CommentEdit { post: id(21), comment: id(23), text: "prr".into() },
        Action::CommentDelete { post: id(21), comment: id(23) },
        Action::FollowPerson { account: id(4), following: true },
        Action::FollowSpace { space, following: false, server: Some("other.example".into()) },
        Action::SpaceOpen { space, open: true },
        Action::ProfileChange { display: Some("Mochi".into()), bio: None, color: Some("#7fb2ff".into()), avatar: Some(a_file().media), banner: Some(String::new()), page: Some(a_page()), style: Some(Box::new(a_style())), plain: true },
        Action::GuestbookSign { account: id(1), signature: id(2), text: "Hi".into() },
        Action::GuestbookRemove { account: id(1), signature: id(2) },
        Action::CommissionAgree { account: id(1), commission: id(2), title: "For Luna".into(), agree: true },
        Action::CommissionWait { account: id(1), on: true },
        Action::PostsSeen { space, n: 5 },
        Action::NewsWrite { space, text: "Meow".into(), tell: true },
        Action::NewsSeen { space, at: 7 },
        Action::SpacesOrder { spaces: vec![space] },
        Action::DmAway { space, n: 7 },
        Action::PreviewsSet(Previews { show: LinksAs::Cards, dms: true }),
        Action::ActivitySeen { n: 5 },
        Action::VoiceMove { space, account: id(4), channel: Some(channel) },
        Action::VoiceState { space, channel, muted: true, deaf: false, screen: true },
    ] {
        same(FromApp::Do { id: 3, action });
    }

    for query in [Query::Posts { text: "#cats".into(), before: Some(5), following: false }, Query::Tags {}, Query::Likes { post: id(21), comment: Some(id(23)) }, Query::Feed { feed: Feed::Person(id(4)), before: Some(5), files: true, videos: false, mine: false }, Query::Feed { feed: Feed::WatchFollowing, before: None, files: false, videos: false, mine: false }, Query::Feed { feed: Feed::Hidden, before: None, files: false, videos: false, mine: false }, Query::Feed { feed: Feed::Person(id(4)), before: None, files: false, videos: true, mine: false }, Query::Videos { text: "nap".into(), before: Some(5) }, Query::Stories { home: true }, Query::Streams { by: Some(id(4)), before: Some(5) }, Query::Stream { stream: id(40) }, Query::StreamLines { stream: id(40), before: 5 }, Query::StreamSetup {}, Query::StreamMuted {}, Query::Post { post: id(21) }, Query::Comments { post: id(21), before: 5 }, Query::Profile { name: "@mochi:purr.example".into() }, Query::People { accounts: vec![id(4)] }, Query::Follows {}, Query::Circle { account: id(4), following: true, after: Some(id(5)) }, Query::Picked { account: id(4), posts: vec![id(21)] }, Query::Feed { feed: Feed::Liked, before: None, files: false, videos: false, mine: false }, Query::Activity { before: Some(5), mentions: true }, Query::Keys {}, Query::DmKeys { space, claim: true }, Query::Voice { space, channel }, Query::Members { space, after: Some(id(4)) }, Query::Invites { space }, Query::Invite { invite: id(5), server: None }, Query::Bans { space }, Query::Audit { space, before: Some(9) }, Query::Media { media: vec!["ab".into()] }, Query::Upload { upload: id(3), size: 5 }, Query::Search { space, channel: Some(channel), text: "cat".into(), author: Some("@mochi:x".into()), files: true, links: false, before: Some((3, id(4))) }] {
        same(FromApp::Get { id: 4, query });
    }
    let (by, at) = ("@mochi:purr.example".to_owned(), 7);
    for answer in [
        Answer::Members { members: vec![a_member()], more: true, called: vec![(id(4), "Mochi the cat".into())] },
        Answer::Feed { posts: vec![a_post()], more: true, at: 9, files: files() },
        Answer::Post { post: Box::new(a_post()), comments: vec![a_comment()], more: false, files: files() },
        Answer::Comments { comments: vec![a_comment()], more: true, files: files() },
        Answer::Profile { profile: Box::new(Profile { person: a_person(), bio: "A cat".into(), color: "#7fb2ff".into(), banner: Some(a_file()), page: a_page(), style: Some(Box::new(a_style())), hidden: true, brought: true, following: true, followers: Some(2), follows: Some(3), waiting: true, pinned: Some(Box::new(a_post())) }), files: files() },
        Answer::People { people: vec![a_person()], files: files() },
        Answer::Tags { tags: vec![Trend { tag: "cats".into(), posts: 3 }] },
        Answer::Follows { people: vec![a_person()], spaces: vec![space], open: vec![InSpace { id: space, name: "Cats".into() }], files: files() },
        Answer::Activity { activity: vec![Activity { id: id(25), n: 1, at, what: Happened::Reply, by: a_person(), space: None, channel: None, server: None, post: id(21), about: Some(id(23)), quote: true, remark: true, text: "purr".into(), seen: true }], more: false, files: files() },
        Answer::Stories { people: vec![StoriesOf { by: a_person(), stories: vec![a_story()] }], more: true, files: files() },
        Answer::Streams { live: vec![a_stream(true)], ended: vec![a_stream(false)], more: true, files: files() },
        Answer::Stream(Box::new(StreamPage { stream: a_stream(true), watch: Some("/api/v1/streams/watch/t/index.m3u8".into()), full: true, replay: vec![], lines: vec![a_line()], more: true, at: 5, moderator: false, muted: Some(0), worn: vec![("@mochi:purr.example".into(), vec![Badge { id: id(1), text: "STAR".into(), color: "#aa66ff".into() }])], files: files() })),
        Answer::Stream(Box::new(StreamPage { stream: a_stream(false), watch: None, full: false, replay: vec![Replay { seconds: 60, size: 5, path: "/api/v1/streams/replay/t/0.mp4".into() }], lines: vec![], more: false, at: 0, moderator: true, muted: None, worn: vec![], files: files() })),
        Answer::StreamLines { lines: vec![a_line()], more: false, files: files() },
        Answer::StreamSetup(Box::new(StreamSetup { title: "Naps".into(), cover: Some(a_file()), address: "rtmp://purr.example/live".into(), key: "k?key=s".into(), whip: "/api/v1/streams/whip/k".into(), bearer: "s".into(), bitrate: 6000, live: Some(id(40)), resting: Some(5), by_admin: true, problem: Some(StreamProblem::TooFast), files: files() })),
        Answer::StreamMuted { people: vec![Muted { person: a_person(), seconds: Some(5) }, Muted { person: a_person(), seconds: None }], files: files() },
        Answer::Invites { invites: vec![Invite { id: id(5), by: by.clone(), used: 1, uses: Some(2), until: None, to: Some(by.clone()) }] },
        Answer::Invite { space: a_space(), members: 3 },
        Answer::Bans { bans: vec![Ban { account: id(4), name: by.clone(), by: by.clone(), reason: "hissing".into(), at }] },
        Answer::Keys(MyKeys { keys: Some(keys()), backup: Some(bytes()), device: Some(bytes()), packages: 3, asking: vec![Asking { session: id(5), app: "phone".into(), at: 3, key: bytes() }], given: Some(bytes()), old: true }),
        Answer::DmKeys { people: vec![PersonKeys { keys: keys(), name: by.clone(), devices: vec![DeviceKeys { device: device(), package: Some(bytes()) }] }], group: 2, starts: Some(starts()) },
        Answer::Voice { address: "wss://calls.example".into(), token: "t".into() },
        Answer::Audit { lines: vec![Audit { id: 1, at, by: by.clone(), action: "member.kick".into(), about: by.clone(), detail: String::new() }], more: false },
    ] {
        same(FromServer::Got { id: 4, answer });
    }

    let counts = BTreeMap::from([(channel, Counts { unread: 1, read: 2, last: 3, mentions: 1 })]);
    // Events hold values, and JSON has no bytes. Apps never see it: the wire is CBOR.
    let plain = Message { files: vec![], embeds: vec![], secret: None, ..message() };
    let (kind, data) = Change::MessageNew(plain).parts();
    let event = Event { n: 5, at: 7, by: "@mochi:purr.example".into(), channel: Some(channel), kind, data };
    same(FromServer::Welcome { protocol: 1, session: id(5), features: vec![], time: 1, limits: Limits { message: MAX_TEXT, upload: 5, video: 9 } });
    same(FromServer::Batch { log: LogId::Space(space), epoch: 1, from: 5, to: 6, events: vec![event], counts: counts.clone() });
    let state = Snapshot::Space { space: a_space(), roles: vec![a_role()], me: a_member(), channels: vec![a_channel()], counts, emotes: vec![Emote { id: id(8), name: "blep".into(), media: a_file().media, used: Used::Sticker }], calls: vec![in_call()], posts: PostsAt { last: 5, seen: 4, news: 7 }, events: vec![an_event()] };
    same(FromServer::Snapshot { log: LogId::Space(space), at: Position { epoch: 1, n: 6 }, state });
    same(FromServer::Gone { log: LogId::Space(space) });
    same(FromServer::Opened { id: 1, channel, at: 6, joined: true, messages: vec![message()], pins: Some(3) });
    same(FromServer::History { id: 1, channel, start: true, end: false, messages: vec![message()] });
    same(FromServer::Done { id: 3, log: LogId::Space(space), n: 7 });
    same(FromServer::Error { id: Some(3), failure: Failure { code: Code::SlowDown, wait: Some(5), reference: None, word: Some("hiss".into()) } });
    same(FromServer::Error { id: None, failure: Code::TooOld.into() });
    same(FromServer::Going { wait: 1000 });
    same(FromServer::Move { space, channel });
    let here = Here { name: "@mochi:purr.example".into(), state: Presence::Away, text: "Napping".into() };
    same(FromServer::Here { whole: true, people: vec![here], me: Some(Status::default()) });
    same(FromServer::Typing { channel, name: "@mochi:purr.example".into(), words: "purring".into(), on: true });
    same(FromServer::Reads { channel, whole: false, reads: vec![("@mochi:purr.example".into(), 7)] });
    same(FromServer::Stream { stream: id(40), at: 5, hole: true, lines: vec![a_line()], now: Some(StreamNow { live: true, away: true, viewers: 3 }), title: Some("Naps".into()), gone: false, files: files() });
    same(FromServer::Stream { stream: id(40), at: 5, hole: false, lines: vec![], now: None, title: None, gone: true, files: Addresses::default() });
    same(FromApp::WatchStream { stream: Some(id(40)), after: 5 });
    same(FromApp::WatchStream { stream: None, after: 0 });
    same(FromServer::Now { feed: Some((Feed::Home, 3)), activity: None, faces: vec![] });
    same(FromServer::Now { feed: None, activity: Some(3), faces: vec![] });
    same(FromServer::Now { feed: None, activity: None, faces: vec!["@luna:purr.example".into()] });
    same(FromApp::Watch { feed: Some(Feed::Space(space)), after: 5 });
    same(FromApp::Watch { feed: None, after: 0 });
    same(FromApp::Use { active: false, here: true, notices: false, channel: None });
    same(FromApp::Use { active: true, here: false, notices: true, channel: Some(channel) });
    same(FromApp::Shown { message: message_id });
    same(FromApp::Typing { space, channel, on: true });
    same(FromApp::Do { id: 1, action: Action::StatusSet { status: Status { state: Presence::Offline, text: "Napping".into(), typing: "purring".into(), receipts: false } } });
    same(FromServer::Notice(Notice { title: "t".into(), body: "b".into(), url: "/s".into(), tag: "c".into(), message: Some(message_id), quiet: true }));
    let state = Snapshot::Account { account: Account { id: id(4), name: "@mochi:purr.example".into() }, spaces: vec![space], levels: vec![LevelSet { space, channel: None, level: Level::Nothing }], security: vec![SecurityNote { n: 1, at: 2, what: "password".into(), session: None }], blocked: vec![], nsfw: vec![id(21)], saved: vec![], reminders: vec![a_reminder()], order: vec![space], previews: Previews { show: LinksAs::Links, dms: true }, away: [(space, 7)].into() };
    same(FromServer::Snapshot { log: LogId::Account(id(4)), at: Position { epoch: 1, n: 1 }, state });
}

#[test]
fn every_change_reads_back() {
    for change in [
        Change::SpaceChanged(a_space()),
        Change::RoleChanged(a_role()),
        Change::RoleDeleted { role: id(6) },
        Change::RoleOrdered { roles: vec![id(6)] },
        Change::ChannelChanged(a_channel()),
        Change::ChannelDeleted { channel: id(2) },
        Change::MemberJoined(a_member()),
        Change::MemberChanged(a_member()),
        Change::MemberLeft { account: id(4) },
        Change::MessageNew(message()),
        Change::MessageEdited(message()),
        Change::MessageDeleted { id: id(9), thread: None },
        Change::MessageNsfw { id: id(9), nsfw: true, forced: true, own: true },
        Change::NsfwMine { id: id(9), nsfw: true },
        Change::VoiceJoined(in_call()),
        Change::VoiceLeft { channel: id(2), account: id(4) },
        Change::SpaceJoined { space: id(1) },
        Change::SpaceGone { space: id(1) },
        Change::Read { channel: id(2), n: 4 },
        Change::Security { what: "password".into(), session: Some(id(5)) },
        Change::SecuritySeen { n: 3 },
        Change::KeysChanged {},
        Change::SpacePosts { last: 5 },
        Change::EventChanged(CalendarEvent { mine: None, ..an_event() }),
        Change::EventDeleted { event: id(30) },
        Change::EventAnswered { event: id(30), account: id(4), coming: None, going: 1, interested: 0 },
        Change::ReminderSet(a_reminder()),
        Change::ReminderDropped { message: id(9) },
        Change::PostsSeen { space: id(1), n: 5 },
        Change::NewsSeen { space: id(1), at: 7 },
        Change::SpacesOrdered { spaces: vec![id(1)] },
        Change::DmAway { space: id(1), n: 7 },
        Change::PreviewsSet(Previews { show: LinksAs::Links, dms: false }),
        Change::Level { space: id(1), channel: Some(id(2)), level: None },
    ] {
        let (kind, data) = change.parts();
        let event = Event { n: 1, at: 1, by: String::new(), channel: None, kind, data };
        assert_eq!(event.change(), Some(change));
    }
}

fn a_state() -> State {
    State { space: a_space(), owner: Account { id: id(4), name: "@mochi:purr.example".into() }, roles: vec![a_role()], channels: vec![a_channel()], emotes: vec![], calls: vec![in_call()], events: vec![an_event()], attending: vec![Attending { event: id(30), account: id(4), coming: Coming::Going }] }
}

fn a_plan() -> Plan {
    Plan { title: "Movie night".into(), text: "Bring fish".into(), start: 10, end: Some(20), channel: Some(id(2)), place: String::new(), party: Some(Party { url: "https://youtu.be/dQw4w9WgXcQ".into(), listen: true }) }
}

fn an_event() -> CalendarEvent {
    CalendarEvent { id: id(30), plan: a_plan(), by: "@mochi:purr.example".into(), going: 2, interested: 1, mine: Some(Coming::Going) }
}

fn a_reminder() -> Reminder {
    Reminder { message: id(9), space: id(1), channel: id(2), at: 77 }
}

fn everything_between_servers() -> (Vec<FromPeer>, Vec<ToPeer>, Vec<PeerAsk>) {
    let by = Account { id: id(5), name: "@luna:other.example".into() };
    let at = Position { epoch: 2, n: 9 };
    let event = Event { n: 7, at: 1, by: by.name.clone(), channel: Some(id(2)), kind: "message.deleted".into(), data: cbor!({ "message" => "00000000-0000-0000-0000-000000000003" }).expect("a value") };
    let news = vec![
        News::Post(Box::new(a_post())), News::PostGone { id: id(8) }, News::Story { id: id(9), by: a_person(), at: 5, text: "a nap".into(), file: Some(Box::new(a_file())) }, News::StoryGone { id: id(9) },
        News::Comment(a_post().remark.expect("a comment")), News::CommentGone { id: id(10) },
        News::Person(a_person()), News::Keys(Box::new(PersonKeys { keys: keys(), name: by.name.clone(), devices: vec![DeviceKeys { device: device(), package: None }] })),
    ];
    let told = Told::Happened { id: id(11), account: id(4), what: Happened::Comment, by: a_person(), at: 6, post: id(8), about: Some(id(10)), quote: true, remark: true, text: "purr".into() };
    (
        vec![FromPeer::Hello { protocol: 1, everyone: true, calls: Some("wss://calls.other.example".into()), spaces: [(id(1), at)].into(), news: at, knows: vec!["signed_in".into()] }],
        vec![
            ToPeer::Welcome { protocol: 1, time: 3, everyone: false, calls: None }, ToPeer::Whole { space: id(1), at, state: a_state() },
            ToPeer::Members { space: id(1), members: vec![Placed { member: a_member(), since: 1, changed: 2 }], more: false },
            ToPeer::Batch { space: id(1), epoch: 2, from: 5, to: 9, events: vec![event], state: Some(a_state()) }, ToPeer::Gone { space: id(1) }, ToPeer::Here { people: vec![] }, ToPeer::Typing { space: id(1), channel: id(2), name: "@mochi:purr.example".into(), words: String::new(), on: true }, ToPeer::Reads { space: id(1), channel: id(2), reads: vec![] }, ToPeer::News { at, news },
        ],
        vec![
            PeerAsk::Do { by: by.clone(), session: id(6), action: Action::MessageSend { space: id(1), channel: id(2), message: id(3), text: "hi".into(), reply: None, thread: None, poll: None, files: vec![a_file()], secret: None, nsfw: false }, known: vec![a_file()] },
            PeerAsk::Get { by, session: id(6), query: Query::Post { post: id(8) } }, PeerAsk::Before { space: id(1), channel: id(2), before: 40 }, PeerAsk::Keys { accounts: vec![id(4)], claim: true }, PeerAsk::Directory { known: "ab".into() }, PeerAsk::Comment { post: id(8), comment: id(10) },
            PeerAsk::Tell { told }, PeerAsk::Tell { told: Told::Here { people: vec![] } }, PeerAsk::Tell { told: Told::Typing { space: id(1), channel: id(2), name: "@mochi:purr.example".into(), words: String::new(), on: false } }, PeerAsk::Tell { told: Told::Reads { space: id(1), channel: id(2), reads: vec![("@mochi:purr.example".into(), 3)] } }, PeerAsk::Tell { told: Told::Open { account: id(5), by: a_person(), at: 6 } }, PeerAsk::Tell { told: Told::Move { account: id(5), space: id(1), channel: id(2) } },
        ],
    )
}

#[test]
fn what_servers_say_reads_back() {
    let (from, to, asks) = everything_between_servers();
    from.into_iter().for_each(same);
    // Only as CBOR: news is read one by one, which JSON's way to write bytes doesn't survive.
    to.into_iter().for_each(|frame| assert_eq!(decode::<ToPeer>(&encode(&frame)), Ok(frame)));
    asks.into_iter().for_each(same);
    same(AboutServer { server: "purr.example".into(), protocols: vec![1], origin: "https://purr.example".into(), key: "a".repeat(44), calls: None, relay: false });
    same(RelayAsk { listed: true });
    same(RelayAnswer { waiting: false, nodes: vec!["purr.example".into()], blocked: vec![] });
}

/// What servers of version 1 send. If this fails, a server that isn't updated yet can't talk to this one.
#[test]
fn version_1_between_servers_still_reads() {
    let (space, channel, luna) = ("00000000-0000-0000-0000-000000000001", "00000000-0000-0000-0000-000000000002", "00000000-0000-0000-0000-000000000005");
    let hello = cbor!({ "t" => "hello", "protocol" => 1, "news" => { "epoch" => 0, "n" => 0 } }).expect("a value");
    assert_eq!(decode::<FromPeer>(&encode(&hello)), Ok(FromPeer::Hello { protocol: 1, everyone: false, calls: None, spaces: Default::default(), news: Position { epoch: 0, n: 0 }, knows: vec![] }));
    let asked = cbor!({
        "ask" => "do", "as" => { "id" => luna, "name" => "@luna:other.example" }, "session" => luna,
        "action" => "message.send", "data" => { "space" => space, "channel" => channel, "message" => luna, "text" => "hi" }
    }).expect("a value");
    let action = Action::MessageSend { space: id(1), channel: id(2), message: id(5), text: "hi".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false };
    assert_eq!(decode::<PeerAsk>(&encode(&asked)), Ok(PeerAsk::Do { by: Account { id: id(5), name: "@luna:other.example".into() }, session: id(5), action, known: vec![] }));
    let asked = cbor!({ "ask" => "before", "space" => space, "channel" => channel, "before" => 40 }).expect("a value");
    assert_eq!(decode::<PeerAsk>(&encode(&asked)), Ok(PeerAsk::Before { space: id(1), channel: id(2), before: 40 }));
    let batch = cbor!({ "t" => "batch", "space" => space, "epoch" => 1, "from" => 3, "to" => 4, "events" => [] }).expect("a value");
    assert_eq!(decode::<ToPeer>(&encode(&batch)), Ok(ToPeer::Batch { space: id(1), epoch: 1, from: 3, to: 4, events: vec![], state: None }));
    let news = cbor!({ "t" => "news", "at" => { "epoch" => 1, "n" => 3 }, "news" => [{ "news" => "post_gone", "data" => { "id" => space } }, { "news" => "poem", "data" => { "lines" => 3 } }] }).expect("a value");
    assert_eq!(decode::<ToPeer>(&encode(&news)), Ok(ToPeer::News { at: Position { epoch: 1, n: 3 }, news: vec![News::PostGone { id: id(1) }, News::Unknown] }), "news it doesn't know");
    // Frames and requests of a later version.
    assert_eq!(decode::<ToPeer>(&encode(&cbor!({ "t" => "sparkle", "how_many" => 3 }).expect("a value"))), Ok(ToPeer::Unknown));
    assert_eq!(decode::<PeerAsk>(&encode(&cbor!({ "ask" => "sparkle", "how_many" => 3 }).expect("a value"))), Ok(PeerAsk::Unknown));
}

/// What version 1 looks like on the wire. If this fails, apps already out there can't read us.
#[test]
fn version_1_still_reads() {
    let sent = cbor!({
        "t" => "do", "id" => 31, "action" => "message.send",
        "data" => { "space" => "00000000-0000-0000-0000-000000000001", "channel" => "00000000-0000-0000-0000-000000000002",
                    "message" => "00000000-0000-0000-0000-000000000003", "text" => "morning **all**" }
    }).expect("a value");
    let action = Action::MessageSend { space: id(1), channel: id(2), message: id(3), text: "morning **all**".into(), reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false };
    assert_eq!(decode::<FromApp>(&encode(&sent)), Ok(FromApp::Do { id: 31, action }));

    // Posts from before there were videos.
    let post = "00000000-0000-0000-0000-000000000003";
    let sent = cbor!({ "t" => "do", "id" => 32, "action" => "post.create", "data" => { "post" => post, "audience" => "public", "text" => "hi" } }).expect("a value");
    let action = Action::PostCreate { post: id(3), audience: Audience::Public, text: "hi".into(), files: vec![], repost: None, video: None, nsfw: false, warning: String::new() };
    assert_eq!(decode::<FromApp>(&encode(&sent)), Ok(FromApp::Do { id: 32, action }));
    let sent = cbor!({ "t" => "do", "id" => 33, "action" => "post.edit", "data" => { "post" => post, "text" => "ho" } }).expect("a value");
    assert_eq!(decode::<FromApp>(&encode(&sent)), Ok(FromApp::Do { id: 33, action: Action::PostEdit { post: id(3), text: "ho".into(), video: None } }));
    let sent = cbor!({ "t" => "get", "id" => 34, "get" => "feed", "data" => { "feed" => "home" } }).expect("a value");
    assert_eq!(decode::<FromApp>(&encode(&sent)), Ok(FromApp::Get { id: 34, query: Query::Feed { feed: Feed::Home, before: None, files: false, videos: false, mine: false } }));
    let limits = cbor!({ "message" => 4000, "upload" => 5 }).expect("a value");
    assert_eq!(limits.deserialized::<Limits>().expect("still reads"), Limits { message: 4000, upload: 5, video: 0 });
}

#[test]
fn a_later_version_can_add_things() {
    let frame = cbor!({ "t" => "sparkle", "how_many" => 3 }).expect("a value");
    assert_eq!(decode::<FromServer>(&encode(&frame)), Ok(FromServer::Unknown));
    assert_eq!(decode::<FromApp>(&encode(&frame)), Ok(FromApp::Unknown));
    let frame = cbor!({ "t" => "going", "wait" => 5, "why" => "update" }).expect("a value");
    assert_eq!(decode::<FromServer>(&encode(&frame)), Ok(FromServer::Going { wait: 5 }));
    let frame = cbor!({ "t" => "error", "id" => 1, "code" => "too_sparkly" }).expect("a value");
    assert_eq!(decode::<FromServer>(&encode(&frame)), Ok(FromServer::Error { id: Some(1), failure: Code::Unknown.into() }));

    let mut role = Value::serialized(&a_role()).expect("a value");
    if let Value::Map(fields) = &mut role {
        fields.last_mut().expect("its permissions").1 = Value::Array(vec![Value::Text("cat.pet".into()), Value::Text("admin".into())]);
    }
    assert_eq!(role.deserialized::<Role>().expect("still reads").can, [Permission::Admin].into(), "a permission we don't know");
    let channel = cbor!({ "id" => "00000000-0000-0000-0000-000000000002", "name" => "cinema", "kind" => "cinema", "position" => 1 }).expect("a value");
    assert_eq!(channel.deserialized::<Channel>().expect("still reads").kind, Kind::Unknown);

    let page = cbor!([{ "block" => "hologram", "data" => { "open" => true } }, { "block" => "text", "data" => { "text" => "hi" } }]).expect("a value");
    assert_eq!(page.deserialized::<Page>().ok(), Some(Page(vec![PageBlock::Unknown, PageBlock::Text { title: String::new(), side: Side::Left, text: "hi".into() }])));

    let event = Event { n: 1, at: 1, by: String::new(), channel: None, kind: "cat.sat".into(), data: Value::Text("on the mat".into()) };
    assert_eq!(event.change(), None);
    assert_eq!(decode::<Event>(&encode(&event)), Ok(event), "kept as it came");
}

#[test]
fn rubbish_is_an_error_and_not_a_crash() {
    for bytes in [&b""[..], b"\xff", b"hello", &[0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], &[0x81; 5000]] {
        assert!(decode::<FromApp>(bytes).is_err());
    }
}
