//! Watch Together and Listen Together: one video or song that everyone in a call plays at the same point.
//!
//! Nothing of it goes through the call but who changed what: each device plays the link itself (`web/together.js`).
//! What is on goes from app to app over LiveKit's messages, and no server keeps it: everyone in the call has it, and
//! tells whoever joins. Anyone who may speak may change it. Of two changes at the same moment everyone keeps the same
//! one, whatever order they heard them in, and no device's clock matters.
use std::{collections::BTreeSet, time::Duration};

use dioxus::prelude::*;
use purrlor_core::{now, protocol::{Id, Playable, is_audio, playable}, sleep};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{call::{Calls, State, use_calls}, host, page::{self, use_page}, state::use_app, ui::{Dialog, Field, Icon, Pick}};

/// As long as a link can be.
const MAX_LINK: usize = 2000;

/// What is on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Play {
    pub link: String,
    /// Only to be heard: a small player that goes on while they write elsewhere.
    #[serde(default)]
    pub listen: bool,
    pub playing: bool,
    /// Seconds into it, when this was said.
    pub at: f64,
}

/// The newest change someone made, or heard of.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    /// One more than that of the change before.
    step: u64,
    by: Id,
    /// None once someone ended it.
    play: Option<Play>,
}

/// What apps say to each other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Word {
    Now(Turn),
    /// What is on? From someone whose connection was away.
    Ask,
}

/// A change, and when it came here.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    turn: Turn,
    since: i64,
}

impl Play {
    fn is_fine(&self) -> bool {
        self.link.chars().count() <= MAX_LINK && playable(&self.link).is_some() && self.at.is_finite() && (0.0..1e7).contains(&self.at)
    }

    /// The YouTube video it is, if it is one.
    fn tube(&self) -> Option<String> {
        match playable(&self.link)? {
            Playable::YouTube(id) => Some(id),
            Playable::File => None,
        }
    }

    /// Where it comes from, and the file's name.
    fn place(&self) -> (String, String) {
        let rest = self.link.split_once("://").map_or("", |(_, rest)| rest);
        let rest = rest.split(['?', '#']).next().unwrap_or_default();
        let (site, path) = rest.split_once('/').unwrap_or((rest, ""));
        let name = path.rsplit('/').find(|part| !part.is_empty()).map(unescaped).unwrap_or_else(|| site.to_owned());
        (site.to_lowercase(), name)
    }
}

/// `a%20b` as `a b`, or as it is if that makes no sense.
fn unescaped(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((first, after)) = rest.split_first() {
        let hex = (*first == b'%').then(|| after.get(..2)).flatten().and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        bytes.push(hex.unwrap_or(*first));
        rest = if hex.is_some() { &after[2..] } else { after };
    }
    String::from_utf8(bytes).ok().filter(|text| !text.chars().any(char::is_control)).unwrap_or_else(|| text.to_owned())
}

impl Heard {
    /// Whether another change goes before this one.
    fn yields(&self, turn: &Turn) -> bool {
        (turn.step, turn.by) > (self.turn.step, self.turn.by)
    }

    /// What is on, with where it is by now.
    fn play(&self, now: i64) -> Option<Play> {
        let play = self.turn.play.clone()?;
        let gone = if play.playing { (now - self.since).max(0) as f64 / 1000.0 } else { 0.0 };
        Some(Play { at: play.at + gone, ..play })
    }

    /// As it is told to someone who wasn't there.
    fn word(&self, now: i64) -> Word {
        Word::Now(Turn { play: self.play(now), ..self.turn.clone() })
    }
}

/// How this device plays it. `web/together.js` says so.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
struct Going {
    at: f64,
    long: f64,
    title: String,
    going: bool,
    over: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Together {
    heard: Signal<Option<Heard>>,
    /// Sites whose files someone here said may play.
    agreed: Signal<BTreeSet<String>>,
}

impl Together {
    pub fn new() -> Self {
        Self { heard: use_signal(|| None), agreed: use_signal(BTreeSet::new) }
    }

    /// For another call, or none.
    pub fn forget(mut self) {
        if self.heard.peek().is_some() {
            self.heard.set(None);
        }
    }

    /// What is on, without where it is by now.
    fn is_on(&self) -> Option<Play> {
        self.heard.read().as_ref().and_then(|heard| heard.turn.play.clone())
    }

    /// Something another app in the call said.
    pub fn hear(mut self, calls: Calls, from: &str, text: &str) {
        match serde_json::from_str(text) {
            Ok(Word::Now(turn)) => {
                let news = self.heard.peek().as_ref().is_none_or(|heard| heard.yields(&turn));
                if news && turn.play.as_ref().is_none_or(Play::is_fine) {
                    self.heard.set(Some(Heard { turn, since: now() }));
                }
            }
            Ok(Word::Ask) => self.tell(calls, from),
            Err(_) => {}
        }
    }

    /// Tells one person what is on.
    fn tell(&self, calls: Calls, to: &str) {
        if let Some(heard) = self.heard.peek().as_ref() {
            calls.say(Some(to), &heard.word(now()));
        }
    }

    /// Someone joined. A message may come before they can hear it, so they get two.
    pub fn greet(self, calls: Calls, who: Id) {
        if self.heard.peek().is_none() {
            return;
        }
        dioxus::core::spawn_forever(async move {
            for wait in [700, 2500] {
                sleep(Duration::from_millis(wait)).await;
                self.tell(calls, &who.to_string());
            }
        });
    }

    fn change(mut self, calls: Calls, play: Option<Play>) {
        let Some(by) = calls.me() else { return };
        let step = self.heard.peek().as_ref().map_or(0, |heard| heard.turn.step).saturating_add(1);
        let heard = Heard { turn: Turn { step, by, play }, since: now() };
        calls.say(None, &heard.word(heard.since));
        self.heard.set(Some(heard));
    }

    fn start(mut self, calls: Calls, link: &str, listen: bool) -> bool {
        let link = link.trim().to_owned();
        let play = Play { listen: listen || is_audio(&link), link, playing: true, at: 0.0 };
        if !play.is_fine() {
            return false;
        }
        if play.tube().is_none() {
            self.agreed.write().insert(play.place().0);
        }
        self.change(calls, Some(play));
        true
    }

    fn now(&self) -> Option<Play> {
        self.heard.peek().as_ref().and_then(|heard| heard.play(now()))
    }
}

/// `75.4` as `1:15`.
fn clock(seconds: f64) -> String {
    let all = if seconds.is_finite() { seconds.max(0.0) as u64 } else { 0 };
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// Whether something to watch is on, which takes the place of a shared screen.
pub fn is_film(calls: Calls) -> bool {
    calls.together.is_on().is_some_and(|play| !play.listen)
}

/// What is listened to, below everything else, whatever is on the screen.
#[component]
pub fn Song() -> Element {
    let calls = use_calls();
    let on = use_memo(move || calls.together.is_on().filter(|play| play.listen && calls.now.read().is_some()).map(|play| play.link));
    rsx! {
        for link in on() {
            section { key: "{link}", class: "together song", "aria-label": "Listening together", Player { link: link.clone(), listen: true } }
        }
    }
}

/// What is watched, above the people of the call.
#[component]
pub fn Film() -> Element {
    let calls = use_calls();
    let on = use_memo(move || calls.together.is_on().filter(|play| !play.listen).map(|play| play.link));
    rsx! {
        for link in on() {
            section { key: "{link}", class: "together film", "aria-label": "Watching together", Player { link: link.clone(), listen: false } }
        }
    }
}

/// One link, played where the call is, with what everyone can do about it.
#[component]
fn Player(link: String, listen: bool) -> Element {
    let calls = use_calls();
    let together = calls.together;
    let mut agreed = together.agreed;
    let play = Play { link, listen, playing: true, at: 0.0 };
    let (site, name) = play.place();
    let tube = play.tube();
    let mut going = use_signal(Going::default);
    let mut broken = use_signal(|| false);
    // Where someone is moving it to, before they let go.
    let mut moving = use_signal(|| None::<f64>);
    let own = host::host_name() == site;
    let plays = tube.is_some() || own || agreed.read().contains(&site);
    let now_ = going();
    let on = together.is_on().is_some_and(|play| play.playing);
    let ended = now_.over || now_.long > 0.0 && now_.at >= now_.long;
    let may = calls.may_speak_now();
    let title = if now_.title.is_empty() { if tube.is_some() { "YouTube".to_owned() } else { name } } else { now_.title.clone() };
    let set = move |change: fn(&mut Play, f64), by: f64| {
        if let Some(mut play) = together.now() {
            change(&mut play, by);
            together.change(calls, Some(play));
        }
    };
    let long = now_.long.max(1.0);
    let at = moving().unwrap_or(now_.at).min(long);
    let loud = calls.media_volume(listen);
    let ear = if (calls.deaf)() || loud == 0 { "muted" } else { "volume" };
    let (press, sign) = if on && !ended { ("Pause for everyone", "pause") } else { ("Play for everyone", "play") };
    let what = if listen { "Stop listening together" } else { "Stop watching together" };
    rsx! {
        if !plays {
            div { class: "ask",
                p { "Everyone is playing something from " b { "{site}" } ". Your browser would get it straight from there, so that site would see your address." }
                button { class: "main", r#type: "button", onclick: { let site = site.clone(); move |_| { agreed.write().insert(site.clone()); } }, Icon { name: "play" } "Play it" }
            }
        } else if broken() {
            p { class: "quiet", role: "status", "This can't be played here. " a { href: "{play.link}", target: "_blank", rel: "noopener noreferrer", "Open the link" } }
        } else {
            Frame { link: play.link.clone(), listen, tube: tube.clone(), ongoing: move |now| going.set(now), onbroken: move |()| broken.set(true) }
        }
        div { class: "knobs",
            button { class: "plain", r#type: "button", disabled: !may, title: press, "aria-label": press,
                onclick: move |_| match (ended, on) {
                    (true, _) => set(|play, _| (play.playing, play.at) = (true, 0.0), 0.0),
                    (false, on) => set(|play, on| play.playing = on == 0.0, f64::from(u8::from(on))),
                },
                Icon { name: sign }
            }
            span { class: "title", title: "{title}", "{title}" }
            input { r#type: "range", class: "seek", "aria-label": "Where it is, for everyone", min: "0", max: "{long}", step: "1", value: "{at}", disabled: !may || !plays,
                oninput: move |event| moving.set(event.value().parse().ok()),
                onchange: move |event| {
                    moving.set(None);
                    if let Ok(to) = event.value().parse() {
                        going.write().at = to;
                        set(|play, to| play.at = to, to);
                    }
                },
            }
            span { class: "time", "{clock(at)} / {clock(now_.long)}" }
            label { class: "loud", title: "How loud it is for you",
                Icon { name: ear }
                input { r#type: "range", "aria-label": "How loud it is for you", min: "0", max: "100", step: "5", value: "{loud}", disabled: (calls.deaf)(), oninput: move |event| calls.set_media_volume(listen, event.value().parse().unwrap_or(100)) }
            }
            button { class: "plain", r#type: "button", disabled: !may, title: what, "aria-label": what, onclick: move |_| together.change(calls, None), Icon { name: "close" } }
        }
    }
}

/// The player itself. It follows what everyone hears, as loud as it is wanted here.
#[component]
fn Frame(link: String, listen: bool, tube: Option<String>, ongoing: EventHandler<Going>, onbroken: EventHandler<()>) -> Element {
    let calls = use_calls();
    let together = calls.together;
    let id = use_hook(|| format!("together-{}", Id::new()));
    let mut ready = use_signal(|| false);
    // It plays at the moment, as far as this device knows.
    let mut runs = use_signal(|| true);
    let set = {
        let id = id.clone();
        use_callback(move |()| {
            let heard = together.heard.read().clone();
            let (loud, deaf) = (calls.media_volume(listen), (calls.deaf)());
            if let Some(play) = heard.and_then(|heard| heard.play(now())) {
                page::call("together", &[json!("set"), json!(id), json!({ "playing": play.playing, "at": play.at, "loud": f64::from(loud) / 100.0, "deaf": deaf })]);
            }
        })
    };
    use_effect(move || if ready() { set(()) });
    // A browser may play nothing before someone touches the page: then it says so, a moment after it should have begun.
    let mut stuck = use_signal(|| false);
    use_effect(move || {
        let wanted = together.is_on().is_some_and(|play| play.playing) && ready() && !runs();
        if !wanted {
            return stuck.set(false);
        }
        spawn(async move {
            sleep(Duration::from_millis(1500)).await;
            if !*runs.peek() && together.is_on().is_some_and(|play| play.playing) {
                stuck.set(true);
            }
        });
    });
    let about = json!({ "id": id, "link": link, "tube": tube, "listen": listen, "at": together.now().map_or(0.0, |play| play.at) }).to_string();
    let about = use_hook(|| about);
    use_page("playing", about, move |news: Value| {
        if news["ready"] == true {
            ready.set(true);
        } else if news["broken"] == true || news["unfetched"] == true {
            onbroken.call(());
        } else if let Ok(now) = Going::deserialize(&news["going"]) {
            if *runs.peek() != (now.going || now.over) {
                runs.set(now.going || now.over);
            }
            ongoing.call(now);
        }
    });
    rsx! {
        div { class: if listen && tube.is_none() { "frame unseen" } else { "frame" },
            div { id: "{id}" }
            if stuck() {
                button { class: "main", r#type: "button", onclick: move |_| set(()), Icon { name: "play" } "Press to play" }
            }
        }
    }
}

/// Asks for a link to play for everyone in the call.
#[component]
pub fn StartTogether(onclose: EventHandler<()>) -> Element {
    let calls = use_calls();
    let link = use_signal(String::new);
    let mut listen = use_signal(|| false);
    let mut wrong = use_signal(String::new);
    let song = use_memo(move || is_audio(link.read().trim()));
    let hint = if listen() || song() {
        "Plays for everyone in the call at the same point, in a small player that goes on while you write elsewhere. YouTube's player has to stay in sight, so there it is small."
    } else {
        "Plays for everyone in the call at the same point, above the people in it. Nobody has to share their screen."
    };
    rsx! {
        Dialog { title: "Play something together", onclose: move |()| onclose.call(()),
            form { class: "body",
                onsubmit: move |event| {
                    event.prevent_default();
                    if calls.together.start(calls, &link.peek(), *listen.peek()) {
                        onclose.call(());
                    } else {
                        wrong.set("That isn't a link to a YouTube video or to a file.".into());
                    }
                },
                Pick { label: "How", at: if listen() || song() { "listen" } else { "watch" }, options: vec![("watch".into(), "Watch together".into()), ("listen".into(), "Listen together".into())], disabled: song(), onpick: move |how| listen.set(how == "listen") }
                Field { label: "Link", value: link, most: MAX_LINK as i64, placeholder: "https://youtu.be/…", hint: "YouTube, or a video or sound file.", focus: true }
                p { class: "quiet", "{hint}" }
                if !wrong().is_empty() { p { class: "wrong", role: "alert", "{wrong}" } }
                button { class: "main", if listen() || song() { "Start listening" } else { "Start watching" } }
            }
        }
    }
}

/// In a voice channel with a watch party that is on: one press starts it for everyone.
#[component]
pub fn StartParty(space: Id, channel: Id) -> Element {
    let (app, calls) = (use_app(), use_calls());
    let events = use_memo(move || app.look(|store| store.calendar(space)));
    let now = crate::calendar::use_clock(false);
    let mut later = use_signal(BTreeSet::<Id>::new);
    // Whoever is there already gets a moment to say what is on.
    let mut settled = use_signal(|| false);
    let on = use_memo(move || calls.now.read().as_ref().is_some_and(|call| call.channel == channel && call.live.state == State::On));
    use_effect(move || {
        if on() {
            spawn(async move {
                sleep(Duration::from_secs(3)).await;
                settled.set(true);
            });
        }
    });
    let party = events().into_iter().find(|event| event.plan.channel == Some(channel) && event.plan.is_live(now()) && !later.read().contains(&event.id)).and_then(|event| Some((event.id, event.plan.title.clone(), event.plan.party?)));
    let Some((id, title, party)) = party.filter(|_| on() && settled() && calls.together.is_on().is_none() && calls.may_speak_now()) else { return rsx! {} };
    rsx! {
        div { class: "party", role: "status",
            p { b { "{title}" } " is on now." }
            button { class: "main", r#type: "button", onclick: { let party = party.clone(); move |_| { calls.together.start(calls, &party.url, party.listen); } }, if party.listen { "Start listening" } else { "Start watching" } }
            button { class: "link", r#type: "button", onclick: move |_| { later.write().insert(id); }, "Not now" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(step: u64, by: Id, link: &str, playing: bool, at: f64) -> Turn {
        Turn { step, by, play: Some(Play { link: link.into(), listen: false, playing, at }) }
    }

    #[test]
    fn everyone_keeps_the_same_of_two_changes_at_once() {
        let (ada, bo) = { let (one, two) = (Id::new(), Id::new()); (one.min(two), one.max(two)) };
        let (one, two) = (turn(3, ada, "https://a.example/1.mp4", true, 0.0), turn(3, bo, "https://a.example/2.mp4", true, 0.0));
        for order in [[&one, &two], [&two, &one]] {
            let mut heard = Heard { turn: turn(2, ada, "https://a.example/0.mp4", false, 9.0), since: 0 };
            for turn in order {
                if heard.yields(turn) {
                    heard = Heard { turn: turn.clone(), since: 0 };
                }
            }
            assert_eq!(heard.turn, two);
        }
        // An end is a change too, and nobody who missed it brings back what was on.
        let over = Heard { turn: Turn { step: 4, by: ada, play: None }, since: 0 };
        assert!(!over.yields(&two) && over.play(1000).is_none());
        assert!(over.yields(&turn(5, ada, "https://a.example/3.mp4", true, 0.0)));
    }

    #[test]
    fn who_joins_hears_where_it_is_by_now() {
        let by = Id::new();
        let at = |heard: &Heard, now| match heard.word(now) { Word::Now(turn) => turn.play.map(|play| play.at), Word::Ask => None };
        assert_eq!(at(&Heard { turn: turn(1, by, "https://a.example/1.mp4", true, 10.0), since: 5000 }, 7500), Some(12.5));
        assert_eq!(at(&Heard { turn: turn(1, by, "https://a.example/1.mp4", false, 10.0), since: 5000 }, 7500), Some(10.0));
        // A clock that was set back meanwhile.
        assert_eq!(at(&Heard { turn: turn(1, by, "https://a.example/1.mp4", true, 10.0), since: 5000 }, 10), Some(10.0));
    }

    #[test]
    fn only_what_can_be_played_is_taken() {
        let play = |link: &str, at| Play { link: link.into(), listen: false, playing: true, at }.is_fine();
        assert!(play("https://youtu.be/dQw4w9WgXcQ", 3.0) && play("https://a.example/b.mp4", 0.0));
        assert!(!play("javascript:alert(1)", 0.0) && !play("https://a.example/b.mp4", f64::NAN) && !play("https://a.example/b.mp4", -1.0) && !play(&format!("https://a.example/{}", "b".repeat(3000)), 0.0));
        let place = |link: &str| Play { link: link.into(), listen: false, playing: true, at: 0.0 }.place();
        assert_eq!(place("https://Cats.example/a/My%20song.mp3?x=1"), ("cats.example".into(), "My song.mp3".into()));
        assert_eq!(place("https://cats.example/"), ("cats.example".into(), "cats.example".into()));
        assert_eq!(place("https://cats.example/50%"), ("cats.example".into(), "50%".into()));
    }

    #[test]
    fn time_as_a_clock_shows_it() {
        assert_eq!([0.0, 75.9, 3661.0, f64::NAN].map(clock), ["0:00", "1:15", "1:01:01", "0:00"]);
    }
}
