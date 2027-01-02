//! Uploads, who gets to see a file, and custom emotes.
#![allow(clippy::unwrap_used)]
mod common;

use std::collections::BTreeSet;

use common::{Live, Server, channel_create, part, png, server, server_with, upload};
use purrlor_protocol::*;
use reqwest::StatusCode;
use sqlx::PgPool;

struct Den {
    server: Server,
    space: Id,
    channel: Id,
    mochi: (String, Live),
    tofu: (String, Live),
}

/// Mochi's Space with a channel, and Tofu in it.
async fn den(db: PgPool) -> Den {
    let server = server(db).await;
    let token = server.sign_up("mochi").await;
    let (mut live, _) = server.hello(&token, &[], 0).await;
    let (space, channel) = live.space().await;
    let other = server.sign_up("tofu").await;
    let (mut tofu, _) = server.hello(&other, &[], 0).await;
    tofu.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
    Den { server, space, channel, mochi: (token, live), tofu: (other, tofu) }
}

/// A channel only its Space's owner sees.
async fn hidden(den: &mut Den) -> Id {
    let channel = Id::new();
    let everyone = Rule { role: den.space, allow: Permissions::default(), deny: [Permission::ChannelSee].into() };
    den.mochi.1.act(Action::ChannelCreate { space: den.space, channel, name: "secret".into(), kind: Kind::Text, parent: None, rules: vec![everyone] }).await.unwrap();
    channel
}

#[sqlx::test]
async fn a_picture_goes_up_and_comes_back(db: PgPool) {
    let mut den = den(db).await;
    let file = upload(&den.server, &den.mochi.0, &png(1200, 600, 1)).await;
    assert_eq!((file.kind.as_str(), file.width, file.height, file.blur.len()), ("image/png", 1200, 600, 28));
    den.mochi.1.attach(den.space, den.channel, "", vec![File { name: "a cat.png".into(), width: 1, ..file.clone() }]).await.unwrap();
    let (_, _, messages) = den.tofu.1.open(den.space, den.channel, 0).await;
    let shown = &messages.last().unwrap().files[0];
    assert_eq!((shown.name.as_str(), shown.width, shown.size, shown.kind.as_str()), ("a cat.png", 1200, file.size, "image/png"), "the server's word, not the app's");

    let query = den.tofu.1.address(&file.media).await.unwrap();
    let answer = den.server.fetch(&file.media, &query).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let header = |name: &str| answer.headers().get(name).map(|value| value.to_str().unwrap().to_owned()).unwrap_or_default();
    assert_eq!(header("content-type"), "image/png");
    assert_eq!(header("x-content-type-options"), "nosniff");
    assert!(header("content-security-policy").starts_with("default-src 'none'"), "{}", header("content-security-policy"));
    assert_eq!(header("content-disposition"), "inline");
    assert_eq!(answer.bytes().await.unwrap().len() as u64, file.size);

    let thumb = den.server.fetch(&file.media, &format!("{query}&size=thumb")).await.bytes().await.unwrap();
    let small = image::load_from_memory(&thumb).unwrap();
    assert_eq!((small.width(), small.height()), (800, 400));
    let some = den.server.http.get(format!("http://{}/media/{}?{query}", den.server.address, file.media)).header("range", "bytes=1-3").send().await.unwrap();
    assert_eq!(some.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(&some.bytes().await.unwrap()[..], b"PNG");
}

#[sqlx::test]
async fn what_is_not_a_picture_is_never_shown_as_one(db: PgPool) {
    let mut den = den(db).await;
    for text in ["<svg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'/>", "<!doctype html><script>alert(1)</script>"] {
        let file = upload(&den.server, &den.mochi.0, text.as_bytes()).await;
        assert_eq!(file.kind, "application/octet-stream");
        den.mochi.1.attach(den.space, den.channel, "", vec![File { name: "x\"\r\n.svg".into(), ..file.clone() }]).await.unwrap();
        let query = den.mochi.1.address(&file.media).await.unwrap();
        let answer = den.server.fetch(&file.media, &format!("{query}&name=x%22%0d%0a.html")).await;
        let header = |name: &str| answer.headers()[name].to_str().unwrap().to_owned();
        assert_eq!(header("content-type"), "application/octet-stream");
        assert_eq!(header("content-disposition"), "attachment; filename*=UTF-8''x%22%0D%0A.html");
    }
    // Broken, or too large to decode, is refused.
    let mut bomb = png(1, 1, 0);
    bomb[16..24].copy_from_slice(&[0, 1, 0x86, 0xa0, 0, 1, 0x86, 0xa0]);
    for bytes in [bomb, b"\x89PNG\r\n\x1a\nnot really".to_vec(), b"\0\0\0\x18ftypheic\0\0\0\0".to_vec()] {
        let (status, answer) = part(&den.server, &den.mochi.0, &format!("upload={}&size={}", Id::new(), bytes.len()), bytes).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    }
}

#[sqlx::test]
async fn large_files_go_in_parts(db: PgPool) {
    let server = server_with(db, |config| (config.limits.upload, config.limits.video) = (10 * 1024 * 1024, 10 * 1024 * 1024)).await;
    let token = server.sign_up("mochi").await;
    let bytes: Vec<u8> = (0..9 * 1024 * 1024_u32).map(|at| (at % 251) as u8).collect();
    let (upload, size, first) = (Id::new(), bytes.len(), PART as usize);
    let query = |at: usize| format!("upload={upload}&size={size}&at={at}");
    let (_, answer) = part(&server, &token, &query(0), bytes[..first].to_vec()).await;
    assert_eq!(answer["have"], first as u64);
    // One that went missing: the app is told where to go on from.
    let (_, answer) = part(&server, &token, &query(first + 5), bytes[first + 5..].to_vec()).await;
    assert_eq!(answer["have"], first as u64);
    let (status, answer) = part(&server, &token, &query(first), bytes[first..].to_vec()).await;
    assert_eq!((status, answer["size"].as_u64()), (StatusCode::OK, Some(size as u64)), "{answer}");
    let file: File = serde_json::from_value(answer).unwrap();
    assert!(server.media.path().join(&file.hash()[..2]).join(file.hash()).exists());

    for (query, body) in [
        (format!("upload={}&size={}", Id::new(), 11 * 1024 * 1024), vec![0; 10]),
        (format!("upload={}&size=5", Id::new()), vec![0; 6]),
        (format!("upload={}&size={}", Id::new(), 9 * 1024 * 1024), vec![0; 9 * 1024 * 1024]),
    ] {
        assert_eq!(part(&server, &token, &query, body).await.0, StatusCode::PAYLOAD_TOO_LARGE, "{query}");
    }
    assert_eq!(std::fs::read_dir(server.media.path().join("tmp")).unwrap().count(), 0, "nothing is left over");
    assert_eq!(part(&server, "", &format!("upload={}&size=5", Id::new()), vec![0; 5]).await.0, StatusCode::UNAUTHORIZED);
}

#[sqlx::test]
async fn a_later_part_cannot_name_a_larger_size(db: PgPool) {
    // Room for one small upload and no more.
    let server = server_with(db, |config| config.limits.uploads = (0.001, 3.0 * 1024.0 * 1024.0)).await;
    let token = server.sign_up("mochi").await;
    let upload = Id::new();
    let (status, answer) = part(&server, &token, &format!("upload={upload}&size=2&at=0"), vec![1]).await;
    assert_eq!((status, answer["have"].as_u64()), (StatusCode::OK, Some(1)));
    let large = 9 * 1024 * 1024;
    let (_, answer) = part(&server, &token, &format!("upload={upload}&size={large}&at=1"), vec![1; 4096]).await;
    assert_eq!(answer["have"], 0, "it is another upload, and it has nothing yet");
    let (status, _) = part(&server, &token, &format!("upload={upload}&size={large}&at=0"), vec![1; 4096]).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test]
async fn a_video_forgets_where_it_was_made(db: PgPool) {
    let den = den(db).await;
    let video = b"\0\0\0\x0cftypisom\0\0\0\x20moov\0\0\0\x18udta\0\0\0\x10\xa9xyz+52.1-01".to_vec();
    let file = upload(&den.server, &den.mochi.0, &video).await;
    let kept = std::fs::read(den.server.media.path().join(&file.hash()[..2]).join(file.hash())).unwrap();
    assert_eq!((file.kind.as_str(), kept.len()), ("video/mp4", video.len()));
    assert!(!kept.windows(4).any(|part| part == b"52.1"));
}

#[sqlx::test]
async fn a_ticket_lets_one_upload_in_from_another_site(db: PgPool) {
    let den_ = den(db).await;
    let (server, mut mochi) = (den_.server, den_.mochi.1);
    let upload = Id::new();
    let Ok(Answer::Upload { query }) = mochi.get(Query::Upload { upload, size: 4 }).await else { panic!("no ticket") };
    let from_elsewhere = |query: String, body: &'static [u8]| server.http.post(format!("http://{}/api/v1/media?{query}", server.address)).header("origin", "dioxus://index.html").body(body).send();
    // Another size, another upload or no ticket: nothing.
    for wrong in [format!("upload={upload}&size=5&{query}"), format!("upload={}&size=4&{query}", Id::new()), format!("upload={upload}&size=4")] {
        assert_eq!(from_elsewhere(wrong.clone(), b"meow").await.unwrap().status(), StatusCode::FORBIDDEN, "{wrong}");
    }
    let answer = from_elsewhere(format!("upload={upload}&size=4&{query}"), b"meow").await.unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    assert_eq!(answer.headers()["access-control-allow-origin"], "*");
}

#[sqlx::test]
async fn knowing_a_hash_gets_nothing(db: PgPool) {
    let mut den = den(db).await;
    let secret = hidden(&mut den).await;
    let picture = png(30, 30, 7);
    let file = upload(&den.server, &den.mochi.0, &picture).await;
    den.mochi.1.attach(den.space, secret, "for me", vec![file.clone()]).await.unwrap();

    // Tofu has the hash, from somewhere. No address, and no message of theirs that shows it.
    assert_eq!(den.tofu.1.address(&file.media).await, None);
    assert_eq!(den.tofu.1.attach(den.space, den.channel, "mine now", vec![file.clone()]).await, Err(Code::NotFound));
    let unknown = File { media: format!("purr.example/{}", "0".repeat(64)), ..file.clone() };
    assert_eq!(den.tofu.1.attach(den.space, den.channel, "", vec![unknown]).await, Err(Code::NotFound), "the same answer as for one that isn't there");
    for media in ["elsewhere.example/".to_owned() + file.hash(), "purr.example/../../etc/passwd".into(), file.hash().into()] {
        assert_eq!(den.tofu.1.attach(den.space, den.channel, "", vec![File { media, ..file.clone() }]).await, Err(Code::NotFound));
    }
    // Addresses can't be made up, changed or moved to another file.
    let mine = den.mochi.1.address(&file.media).await.unwrap();
    let other = upload(&den.server, &den.tofu.0, &png(3, 3, 1)).await;
    let own = den.tofu.1.address(&other.media).await.unwrap();
    let account = |query: &str| query.split('&').next().unwrap().to_owned();
    let until = mine.split('&').nth(1).unwrap();
    for query in [own.clone(), mine.replacen(&account(&mine), &account(&own), 1), mine.replace(until, "until=9999999999"), format!("{mine}x"), String::new()] {
        let status = den.server.fetch(&file.media, &query).await.status();
        assert!(status == StatusCode::NOT_FOUND || status == StatusCode::BAD_REQUEST, "{query}: {status}");
    }
    // The hash says which file it is. A name of another server before it is where the file came from, and no other file.
    assert_eq!(den.server.fetch(&file.media.replace("purr", "other"), &mine).await.bytes().await.unwrap(), picture);

    // Uploading it oneself gives what a new file would, and then it is theirs to use.
    let again = upload(&den.server, &den.tofu.0, &picture).await;
    assert_eq!(again, file);
    assert!(den.tofu.1.address(&file.media).await.is_some());
}

#[sqlx::test]
async fn who_loses_a_channel_loses_its_files(db: PgPool) {
    let mut den = den(db).await;
    let file = upload(&den.server, &den.mochi.0, &png(20, 20, 9)).await;
    den.mochi.1.attach(den.space, den.channel, "look", vec![file.clone()]).await.unwrap();
    let query = den.tofu.1.address(&file.media).await.unwrap();
    assert_eq!(den.server.fetch(&file.media, &query).await.status(), StatusCode::OK);
    // Now they can see it, and so may show it again.
    den.tofu.1.attach(den.space, den.channel, "again", vec![file.clone()]).await.unwrap();
    den.mochi.1.act(Action::ChannelRole { space: den.space, channel: den.channel, role: den.space, allow: Permissions::default(), deny: [Permission::ChannelSee].into(), clear: Permissions::default() }).await.unwrap();
    assert_eq!(den.tofu.1.address(&file.media).await, None, "no new ones");
    assert_eq!(den.server.fetch(&file.media, &query).await.status(), StatusCode::NOT_FOUND, "and the old one is dead");
    assert!(den.mochi.1.address(&file.media).await.is_some());
}

#[sqlx::test]
async fn files_need_permission_and_have_a_limit(db: PgPool) {
    let mut den = den(db).await;
    let file = upload(&den.server, &den.tofu.0, &png(5, 5, 5)).await;
    assert_eq!(den.tofu.1.attach(den.space, den.channel, "", vec![file.clone(); MAX_FILES + 1]).await, Err(Code::TooLarge));
    assert_eq!(den.tofu.1.attach(den.space, den.channel, "  ", vec![]).await, Err(Code::BadRequest));
    den.mochi.1.act(Action::ChannelRole { space: den.space, channel: den.channel, role: den.space, allow: Permissions::default(), deny: [Permission::MessageFiles].into(), clear: Permissions::default() }).await.unwrap();
    assert_eq!(den.tofu.1.attach(den.space, den.channel, "", vec![file]).await, Err(Code::Forbidden));
    den.tofu.1.say(den.space, den.channel, "words still go").await;
}

#[sqlx::test]
async fn a_file_goes_when_nothing_shows_it(db: PgPool) {
    let mut den = den(db).await;
    let path = |file: &File| den.server.media.path().join(&file.hash()[..2]).join(file.hash());
    let shared = upload(&den.server, &den.mochi.0, &png(10, 10, 1)).await;
    let alone = upload(&den.server, &den.mochi.0, &png(900, 900, 2)).await;
    let unused = upload(&den.server, &den.mochi.0, &png(10, 10, 3)).await;
    let first = den.mochi.1.attach(den.space, den.channel, "both", vec![shared.clone(), alone.clone()]).await.unwrap();
    den.mochi.1.attach(den.space, den.channel, "one", vec![shared.clone()]).await.unwrap();
    den.mochi.1.act(Action::MessageDelete { space: den.space, channel: den.channel, message: first }).await.unwrap();
    assert!(path(&shared).exists() && !path(&alone).exists() && !path(&alone).with_extension("thumb").exists());
    assert_eq!(den.mochi.1.address(&alone.media).await, None);

    // What was never sent is kept for a day.
    den.server.app.tidy().await.unwrap();
    assert!(path(&unused).exists());
    sqlx::query("update uploads set at = now() - interval '25 hours'").execute(&den.server.db).await.unwrap();
    den.server.app.tidy().await.unwrap();
    assert!(!path(&unused).exists() && path(&shared).exists());
    assert_eq!(den.server.stored().await, 1);
    // A channel that goes takes its messages' files with it, at the next tidying.
    den.mochi.1.act(channel_create(den.space, Id::new(), "other")).await.unwrap();
    den.mochi.1.act(Action::ChannelDelete { space: den.space, channel: den.channel }).await.unwrap();
    den.server.app.tidy().await.unwrap();
    assert!(!path(&shared).exists());
}

#[sqlx::test]
async fn a_spaces_picture(db: PgPool) {
    let mut den = den(db).await;
    let path = |file: &File| den.server.media.path().join(&file.hash()[..2]).join(file.hash());
    let (first, second) = (upload(&den.server, &den.mochi.0, &png(64, 64, 1)).await, upload(&den.server, &den.mochi.0, &png(64, 64, 2)).await);
    let space = den.space;
    let set = |icon: &str| Action::SpaceChange { space, name: None, description: None, public: None, icon: Some(icon.into()) };
    assert_eq!(den.tofu.1.act(set(&first.media)).await, Err(Code::Forbidden));
    let text = upload(&den.server, &den.mochi.0, b"not a picture").await;
    assert_eq!(den.mochi.1.act(set(&text.media)).await, Err(Code::BadRequest));
    let n = den.mochi.1.act(set(&first.media)).await.unwrap();
    assert_eq!(den.mochi.1.act(set(&first.media)).await, Ok(n), "twice does nothing");

    // It stays when the upload is forgotten, and whoever has an account can see it: the home page and invites show it.
    sqlx::query("update uploads set at = now() - interval '25 hours' where hash = $1").bind(first.hash()).execute(&den.server.db).await.unwrap();
    den.server.app.tidy().await.unwrap();
    let outsider = den.server.sign_up("luna").await;
    let (mut luna, _) = den.server.hello(&outsider, &[], 0).await;
    let Answer::Spaces { spaces, .. } = luna.get(Query::Spaces { text: String::new(), elsewhere: false, server: None, skip: 0 }).await.unwrap() else { panic!() };
    assert_eq!(spaces[0].0.icon.as_ref(), Some(&first.media));
    assert!(luna.address(&first.media).await.is_some());

    // The one before goes, and so does the last.
    den.mochi.1.act(set(&second.media)).await.unwrap();
    assert!(!path(&first).exists() && path(&second).exists());
    den.mochi.1.act(set("")).await.unwrap();
    let (_live, mut frames) = den.server.hello(&den.tofu.0, &[], 1).await;
    let Some(FromServer::Snapshot { state: Snapshot::Space { space, .. }, .. }) = frames.pop() else { panic!() };
    assert_eq!(space.icon, None);
}

#[sqlx::test]
async fn a_channels_picture(db: PgPool) {
    let mut den = den(db).await;
    let secret = hidden(&mut den).await;
    let path = |file: &File| den.server.media.path().join(&file.hash()[..2]).join(file.hash());
    let mut files = Vec::new();
    for n in 1..4 {
        files.push(upload(&den.server, &den.mochi.0, &png(64, 64, n)).await);
    }
    let space = den.space;
    let set = |channel: Id, icon: &str| Action::ChannelChange { space, channel, name: None, topic: None, slowmode: None, nsfw: None, no_players: None, icon: Some(icon.into()) };
    assert_eq!(den.tofu.1.act(set(den.channel, &files[0].media)).await, Err(Code::Forbidden));
    let text = upload(&den.server, &den.mochi.0, b"not a picture").await;
    assert_eq!(den.mochi.1.act(set(den.channel, &text.media)).await, Err(Code::BadRequest));
    den.mochi.1.act(set(den.channel, &files[0].media)).await.expect("a picture");
    den.mochi.1.act(set(secret, &files[1].media)).await.expect("and one on the other");

    // It stays when the upload is forgotten, for whoever sees the channel and nobody else.
    sqlx::query("update uploads set at = now() - interval '25 hours'").execute(&den.server.db).await.expect("later");
    den.server.app.tidy().await.expect("tidied");
    assert!(path(&files[0]).exists() && path(&files[1]).exists());
    assert!(den.tofu.1.address(&files[0].media).await.is_some());
    assert_eq!(den.tofu.1.address(&files[1].media).await, None, "it is on a channel they don't see");
    let outsider = den.server.sign_up("luna").await;
    let (mut luna, _) = den.server.hello(&outsider, &[], 0).await;
    assert_eq!(luna.address(&files[0].media).await, None);
    let (_live, mut frames) = den.server.hello(&den.tofu.0, &[], 1).await;
    let Some(FromServer::Snapshot { state: Snapshot::Space { channels, .. }, .. }) = frames.pop() else { panic!() };
    assert_eq!(channels.iter().map(|channel| channel.icon.as_ref()).collect::<Vec<_>>(), [Some(&files[0].media)]);

    // The one before goes, and so does that of a channel that is deleted.
    let third = upload(&den.server, &den.mochi.0, &png(64, 64, 9)).await;
    den.mochi.1.act(set(den.channel, &third.media)).await.expect("another");
    assert!(!path(&files[0]).exists() && path(&third).exists());
    den.mochi.1.act(Action::ChannelDelete { space, channel: secret }).await.expect("deleted");
    assert!(!path(&files[1]).exists());
    den.mochi.1.act(set(den.channel, "")).await.expect("none");
    let icon: Option<String> = sqlx::query_scalar("select icon from channels where id = $1").bind(den.channel.0).fetch_one(&den.server.db).await.expect("the channel");
    assert_eq!(icon, None);
}

#[sqlx::test]
async fn a_picture_behind_ones_feeds(db: PgPool) {
    let mut den = den(db).await;
    let set = |media: &str, dim| Action::FeedPicture { picture: Some(FeedPicture { media: media.into(), dim }) };
    let file = upload(&den.server, &den.mochi.0, &png(300, 200, 7)).await;
    let theirs = async |live: &mut Live| match live.get(Query::FeedPicture {}).await { Ok(Answer::FeedPicture { picture }) => picture, other => panic!("{other:?}") };
    assert_eq!(den.mochi.1.act(set(&file.media, 91)).await, Err(Code::BadRequest));
    assert_eq!(den.mochi.1.act(set("purr.example/nothing", 50)).await, Err(Code::NotFound));
    den.mochi.1.act(set(&file.media, 60)).await.unwrap();
    den.mochi.1.act(set(&file.media, 35)).await.unwrap();
    assert_eq!(theirs(&mut den.mochi.1).await, Some(FeedPicture { media: file.media.clone(), dim: 35 }));
    // Nobody else sees it, or can take it for theirs.
    assert_eq!(theirs(&mut den.tofu.1).await, None);
    assert_eq!(den.tofu.1.address(&file.media).await, None);
    assert_eq!(den.tofu.1.act(set(&file.media, 35)).await, Err(Code::NotFound));
    // It stays for as long as it is there.
    sqlx::query("delete from uploads").execute(&den.server.db).await.unwrap();
    den.server.app.tidy().await.unwrap();
    assert!(den.mochi.1.address(&file.media).await.is_some());
    den.mochi.1.act(Action::FeedPicture { picture: None }).await.unwrap();
    assert_eq!((theirs(&mut den.mochi.1).await, den.server.stored().await), (None, 0));
}

#[sqlx::test]
async fn emotes(db: PgPool) {
    let mut den = den(db).await;
    let file = upload(&den.server, &den.mochi.0, &png(64, 64, 1)).await;
    let (space, emote) = (den.space, Id::new());
    let add = |emote, name: &str, media: &str| Action::EmoteAdd { space, emote, name: name.into(), media: media.into(), used: Used::Emote };
    assert_eq!(den.tofu.1.act(add(emote, "blep", &file.media)).await, Err(Code::Forbidden));
    for bad in ["B", "Blep", "a b", "é_é", "<x>"] {
        assert_eq!(den.mochi.1.act(add(Id::new(), bad, &file.media)).await, Err(Code::BadRequest), "{bad}");
    }
    let text = upload(&den.server, &den.mochi.0, b"not a picture").await;
    assert_eq!(den.mochi.1.act(add(Id::new(), "text", &text.media)).await, Err(Code::BadRequest));
    let n = den.mochi.1.act(add(emote, "blep", &file.media)).await.unwrap();
    assert_eq!(den.mochi.1.act(add(emote, "blep", &file.media)).await, Ok(n), "twice does nothing");
    assert_eq!(den.mochi.1.act(add(Id::new(), "blep", &file.media)).await, Err(Code::Conflict));

    // Every member gets it, also after the upload is forgotten. Nobody else does.
    sqlx::query("update uploads set at = now() - interval '25 hours'").execute(&den.server.db).await.unwrap();
    den.server.app.tidy().await.unwrap();
    let (_live, mut frames) = den.server.hello(&den.tofu.0, &[], 1).await;
    let Some(FromServer::Snapshot { state: Snapshot::Space { emotes, .. }, .. }) = frames.pop() else { panic!() };
    assert_eq!(emotes, [Emote { id: emote, name: "blep".into(), media: file.media.clone(), used: Used::Emote }]);
    assert!(den.tofu.1.address(&file.media).await.is_some());
    let outsider = den.server.sign_up("luna").await;
    let (mut luna, _) = den.server.hello(&outsider, &[], 0).await;
    assert_eq!(luna.address(&file.media).await, None);

    den.mochi.1.act(Action::EmoteRename { space, emote, name: "mlem".into(), used: Some(Used::Sticker) }).await.unwrap();
    assert_eq!(den.tofu.1.act(Action::EmoteDelete { space, emote }).await, Err(Code::Forbidden));
    den.mochi.1.act(Action::EmoteDelete { space, emote }).await.unwrap();
    assert_eq!(den.tofu.1.address(&file.media).await, None);
    assert_eq!(den.server.stored().await, 0);
    let Ok(Answer::Audit { lines, .. }) = den.mochi.1.get(Query::Audit { space, before: None }).await else { panic!() };
    let done: BTreeSet<&str> = lines.iter().map(|line| line.action.as_str()).filter(|action| action.starts_with("emote")).collect();
    assert_eq!(done, ["emote.add", "emote.delete", "emote.rename"].into());
}

#[sqlx::test]
async fn a_voice_message(db: PgPool) {
    let mut den = den(db).await;
    // As a browser records it: nothing in its first bytes says that it is only sound.
    let bytes = [b"\x1a\x45\xdf\xa3\x42\x82\x84webm".as_slice(), &[7; 64]].concat();
    let recorded = upload(&den.server, &den.mochi.0, &bytes).await;
    assert_eq!(recorded.kind, "video/webm");
    let voice = Voice { length: 2500, wave: vec![0, 128, 255].into() };
    let picture = upload(&den.server, &den.mochi.0, &png(8, 8, 4)).await;
    let (space, channel) = (den.space, den.channel);
    let mut send = async |file: File| {
        let message = den.mochi.1.attach(space, channel, "", vec![file]).await.unwrap();
        let Ok(Answer::Messages { mut messages, .. }) = den.mochi.1.get(Query::Message { space, channel, message }).await else { panic!() };
        messages.remove(0).files.remove(0)
    };
    let sent = send(File { voice: Some(voice.clone()), ..recorded.clone() }).await;
    assert_eq!((sent.kind.as_str(), &sent.voice), ("audio/webm", &Some(voice.clone())));
    // What nobody could have recorded is an ordinary file, and so is a picture that says it speaks.
    let sent = send(File { voice: Some(Voice { length: MAX_VOICE + 1, ..voice.clone() }), ..recorded.clone() }).await;
    assert_eq!((sent.kind.as_str(), &sent.voice), ("video/webm", &None));
    let sent = send(File { voice: Some(voice), ..picture }).await;
    assert_eq!((sent.kind.as_str(), &sent.voice), ("image/png", &None));
}
