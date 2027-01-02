//! Searching, and that it finds only what someone can see now. Also opening a channel in the middle.
#![allow(clippy::unwrap_used)]
mod common;

use common::{Live, Server, png, server, upload};
use purrlor_protocol::*;
use sqlx::PgPool;

struct Den {
    server: Server,
    space: Id,
    channel: Id,
    token: String,
    mochi: Live,
    tofu: Live,
}

async fn den(db: PgPool) -> Den {
    let server = server(db).await;
    let token = server.sign_up("mochi").await;
    let (mut mochi, _) = server.hello(&token, &[], 0).await;
    let (space, channel) = mochi.space().await;
    let other = server.sign_up("tofu").await;
    let (mut tofu, _) = server.hello(&other, &[], 0).await;
    tofu.act(Action::SpaceJoin { space, invite: None, server: None }).await.unwrap();
    Den { server, space, channel, token, mochi, tofu }
}

struct Ask {
    space: Id,
    channel: Option<Id>,
    text: &'static str,
    author: Option<String>,
    files: bool,
    links: bool,
    before: Option<(i64, Id)>,
}

fn ask(space: Id, text: &'static str) -> Ask {
    Ask { space, channel: None, text, author: None, files: false, links: false, before: None }
}

async fn search(live: &mut Live, ask: Ask) -> Result<(Vec<Message>, bool), Code> {
    let Ask { space, channel, text, author, files, links, before } = ask;
    match live.get(Query::Search { space, channel, text: text.into(), author, files, links, before }).await? {
        Answer::Search { hits, more } => Ok((hits.into_iter().map(|hit| hit.message).collect(), more)),
        other => panic!("{other:?}"),
    }
}

async fn found(live: &mut Live, space: Id, text: &'static str) -> Vec<String> {
    search(live, ask(space, text)).await.unwrap().0.into_iter().map(|message| message.text).collect()
}

#[sqlx::test]
async fn words_in_any_language(db: PgPool) {
    let mut den = den(db).await;
    let (space, channel) = (den.space, den.channel);
    let all = [
        "The cats are sleeping", "Kissoille annettiin ruokaa", "Кошки спят на подоконнике", "吾輩は猫である。名前はまだ無い",
        "Die Straße ist naß", "ça a été un été chaud", "see cats.example/naps and foo_bar", "แมวนอนหลับ",
    ];
    for text in all {
        den.mochi.say(space, channel, text).await;
    }
    let tofu = &mut den.tofu;
    assert_eq!(found(tofu, space, "cats sleeping").await, [all[0]]);
    assert_eq!(found(tofu, space, "SLEEP").await, [all[0]], "the start of a word finds it, in any case");
    assert_eq!(found(tofu, space, "kissoi").await, [all[1]]);
    assert_eq!(found(tofu, space, "кошк").await, [all[2]]);
    assert_eq!(found(tofu, space, "猫").await, [all[3]]);
    assert_eq!(found(tofu, space, "名前").await, [all[3]]);
    assert_eq!(found(tofu, space, "straße").await, [all[4]]);
    assert_eq!(found(tofu, space, "été").await, [all[5]]);
    assert_eq!(found(tofu, space, "naps").await, [all[6]]);
    assert_eq!(found(tofu, space, "foo_bar").await, [all[6]]);
    assert_eq!(found(tofu, space, "แมว").await, [all[7]]);
    assert!(found(tofu, space, "dogs").await.is_empty() && found(tofu, space, "前名").await.is_empty());
    // Signs of the query language are only signs.
    for text in ["cats & !dogs", "cats | dogs", "'); drop table messages; --", "cats:*", "(((", "\\ 'x'"] {
        let _ = search(tofu, ask(space, text)).await;
    }
    assert_eq!(found(tofu, space, "cats").await.len(), 2);
}

#[sqlx::test]
async fn gone_and_older_texts_are_never_found(db: PgPool) {
    let mut den = den(db).await;
    let (space, channel) = (den.space, den.channel);
    let (edited, _) = den.mochi.say(space, channel, "the password is hunter").await;
    let (deleted, _) = den.mochi.say(space, channel, "a secret hunter").await;
    den.mochi.act(Action::MessageEdit { space, channel, message: edited, text: "never mind".into(), secret: None }).await.unwrap();
    den.mochi.act(Action::MessageDelete { space, channel, message: deleted }).await.unwrap();
    assert!(found(&mut den.tofu, space, "hunter").await.is_empty());
    assert_eq!(found(&mut den.tofu, space, "mind").await, ["never mind"]);
}

#[sqlx::test]
async fn filters_and_pages(db: PgPool) {
    let mut den = den(db).await;
    let (space, channel) = (den.space, den.channel);
    for at in 0..30 {
        den.mochi.say(space, channel, &format!("meow {at}")).await;
    }
    den.tofu.say(space, channel, "meow https://a.example/x").await;
    let file = upload(&den.server, &den.token, &png(4, 4, 4)).await;
    den.mochi.attach(space, channel, "meow picture", vec![file]).await.unwrap();

    let (first, more) = search(&mut den.tofu, ask(space, "meow")).await.unwrap();
    assert_eq!((first.len(), more, first[0].text.as_str()), (25, true, "meow picture"), "newest first");
    let last = first.last().unwrap();
    let (rest, more) = search(&mut den.tofu, Ask { before: Some((last.at, last.id)), ..ask(space, "meow") }).await.unwrap();
    assert_eq!((rest.len(), more, rest.last().unwrap().text.as_str()), (7, false, "meow 0"));

    let one = |found: (Vec<Message>, bool)| found.0.into_iter().map(|message| message.text).collect::<Vec<_>>();
    assert_eq!(one(search(&mut den.tofu, Ask { files: true, ..ask(space, "") }).await.unwrap()), ["meow picture"]);
    assert_eq!(one(search(&mut den.tofu, Ask { links: true, ..ask(space, "meow") }).await.unwrap()), ["meow https://a.example/x"]);
    assert_eq!(one(search(&mut den.mochi, Ask { author: Some("@tofu:purr.example".into()), ..ask(space, "") }).await.unwrap()).len(), 1);
    assert_eq!(search(&mut den.tofu, ask(space, "")).await, Err(Code::BadRequest));
    assert_eq!(search(&mut den.tofu, ask(space, "!!")).await, Err(Code::BadRequest));
    assert_eq!(search(&mut den.tofu, ask(space, "a b c d e f g h i")).await, Err(Code::TooLarge));
}

#[sqlx::test]
async fn only_where_they_can_look_now(db: PgPool) {
    let mut den = den(db).await;
    let (space, channel, secret) = (den.space, den.channel, Id::new());
    let everyone = Rule { role: space, allow: Permissions::default(), deny: [Permission::ChannelSee].into() };
    den.mochi.act(Action::ChannelCreate { space, channel: secret, name: "secret".into(), kind: Kind::Text, parent: None, rules: vec![everyone] }).await.unwrap();
    den.mochi.say(space, secret, "tuna in secret").await;
    den.mochi.say(space, channel, "tuna for all").await;
    assert_eq!(found(&mut den.tofu, space, "tuna").await, ["tuna for all"]);
    assert_eq!(found(&mut den.mochi, space, "tuna").await, ["tuna for all", "tuna in secret"]);
    for at in [secret, Id::new()] {
        assert_eq!(search(&mut den.tofu, Ask { channel: Some(at), ..ask(space, "tuna") }).await, Err(Code::NotFound));
    }
    // The answer for a hidden channel and for one that isn't there are the same.
    assert_eq!(search(&mut den.mochi, Ask { channel: Some(secret), ..ask(space, "tuna") }).await.unwrap().0.len(), 1);

    // Shut out a moment ago is shut out.
    den.mochi.act(Action::ChannelRole { space, channel, role: space, allow: Permissions::default(), deny: [Permission::ChannelSee].into(), clear: Permissions::default() }).await.unwrap();
    assert!(found(&mut den.tofu, space, "tuna").await.is_empty());
    den.tofu.act(Action::SpaceLeave { space }).await.unwrap();
    assert_eq!(search(&mut den.tofu, ask(space, "tuna")).await, Err(Code::NotFound));
}

#[sqlx::test]
async fn a_channel_opens_in_the_middle(db: PgPool) {
    let mut den = den(db).await;
    let (space, channel) = (den.space, den.channel);
    let mut all = Vec::new();
    for at in 0..120 {
        all.push(den.mochi.say(space, channel, &format!("{at}")).await.1);
    }
    let mut page = async |before, after, around| match den.tofu.ask(|id| FromApp::History { id, space, channel, before, after, around }).await {
        FromServer::History { start, end, messages, .. } => (messages.iter().map(|message| message.text.parse::<i64>().unwrap()).collect::<Vec<_>>(), start, end),
        other => panic!("{other:?}"),
    };
    let (middle, start, end) = page(0, None, Some(all[60])).await;
    assert_eq!((middle.first(), middle.last(), start, end), (Some(&35), Some(&85), false, false));
    let (newer, _, end) = page(0, Some(all[85]), None).await;
    assert_eq!((newer.first(), newer.last(), end), (Some(&86), Some(&119), true));
    let (older, start, _) = page(all[35], None, None).await;
    assert_eq!((older.first(), older.last(), start), (Some(&0), Some(&34), true));
    let (top, start, end) = page(0, None, Some(all[3])).await;
    assert_eq!((top.first(), start, end), (Some(&0), true, false));
    let (bottom, _, end) = page(0, None, Some(all[119])).await;
    assert_eq!((bottom.last(), end), (Some(&119), true));
}
