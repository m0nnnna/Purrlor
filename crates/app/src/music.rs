//! Music from people's pages: what plays, what comes after it, and the player that stays while one goes elsewhere.
use std::time::Duration;

use dioxus::prelude::*;
use purrlor_core::{protocol::{File, Id, Record, Track}, sleep};
use serde_json::json;

use crate::{
    embeds::Playing, files::{self, Picture}, page::{self, use_page}, state::{Open, use_app}, themed::long, ui::{Dialog, Icon},
};

/// A song, with what is shown beside it.
#[derive(Debug, Clone, PartialEq)]
pub struct Song {
    pub track: Track,
    record: String,
    cover: Option<File>,
    link: Option<String>,
    /// Where it is when they play in order.
    place: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Repeat {
    #[default]
    Off,
    All,
    One,
}

/// Songs as they will play, and which of them is on. There is always one.
#[derive(Debug, Clone, PartialEq)]
pub struct Queue {
    songs: Vec<Song>,
    at: usize,
}

impl Queue {
    pub fn now(&self) -> &Song {
        &self.songs[self.at]
    }

    /// All the others in any order after the one that is on, or as they were.
    fn shuffle(&mut self, shuffled: bool, mut random: impl FnMut() -> u32) {
        if shuffled {
            let now = self.songs.remove(self.at);
            self.songs.sort_by_cached_key(|_| random());
            self.songs.insert(0, now);
            self.at = 0;
        } else {
            let place = self.now().place;
            self.songs.sort_by_key(|song| song.place);
            self.at = self.songs.iter().position(|song| song.place == place).unwrap_or(0);
        }
    }

    fn next(&self, repeat: Repeat) -> Option<usize> {
        if self.at + 1 < self.songs.len() { Some(self.at + 1) } else { (repeat == Repeat::All).then_some(0) }
    }

    fn before(&self, repeat: Repeat) -> Option<usize> {
        self.at.checked_sub(1).or_else(|| (repeat == Repeat::All).then(|| self.songs.len() - 1))
    }

    /// Changes two that are still to come.
    fn swap(&mut self, one: usize, other: usize, shuffled: bool) {
        if one.min(other) <= self.at || one.max(other) >= self.songs.len() {
            return;
        }
        self.songs.swap(one, other);
        if !shuffled {
            // That is their order from now on.
            let place = self.songs[one].place;
            self.songs[one].place = self.songs[other].place;
            self.songs[other].place = place;
        }
    }

    fn remove(&mut self, at: usize) {
        if at > self.at && at < self.songs.len() {
            self.songs.remove(at);
        }
    }
}

/// How the sound goes, as the page says.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Sound {
    on: bool,
    at: u32,
    long: u32,
    failed: bool,
    /// The device alone says how loud it is.
    fixed: bool,
}

/// What a song's address may take before one is told that it can't be played.
const PATIENCE: Duration = Duration::from_secs(5);

/// What plays, wherever in the app someone goes meanwhile.
#[derive(Clone, Copy)]
pub struct Tunes {
    pub queue: Signal<Option<Queue>>,
    shuffled: Signal<bool>,
    repeat: Signal<Repeat>,
    loud: Signal<u32>,
    sound: Signal<Sound>,
}

pub fn provide_tunes() {
    let tunes = Tunes { queue: use_signal(|| None), shuffled: use_signal(|| false), repeat: use_signal(Repeat::default), loud: use_signal(|| 100), sound: use_signal(Sound::default) };
    use_context_provider(|| tunes);
}

impl Tunes {
    /// Plays a record from one of its songs on.
    pub fn play(mut self, record: &Record, place: usize, link: impl Fn(&Track) -> Option<String>) {
        let song = |(place, track): (usize, &Track)| Song { track: track.clone(), record: record.title.clone(), cover: record.cover.clone(), link: link(track), place };
        let mut queue = Queue { songs: record.tracks.iter().enumerate().map(song).collect(), at: place };
        if queue.songs.get(place).is_none() {
            return;
        }
        let same = self.queue.peek().as_ref().is_some_and(|old| old.now().track.file == queue.now().track.file);
        if *self.shuffled.peek() {
            queue.shuffle(true, random);
        }
        self.queue.set(Some(queue));
        if same {
            page::call("tune", &[json!("again")]);
        }
    }

    /// Whether it is heard now.
    pub fn sounds(self) -> bool {
        self.sound.read().on
    }

    pub fn toggle(self) {
        page::call("tune", &[json!("toggle")]);
    }

    fn go(mut self, to: Option<usize>) {
        let Some(to) = to else { return };
        let Some((old, new)) = self.queue.peek().as_ref().map(|queue| (queue.now().track.file.media.clone(), queue.songs[to].track.file.media.clone())) else { return };
        if let Some(queue) = self.queue.write().as_mut() {
            queue.at = to;
        }
        if old == new {
            page::call("tune", &[json!("again")]);
        } else {
            let mut sound = self.sound.write();
            (sound.at, sound.failed) = (0, false);
        }
    }

    fn next(self) {
        let to = self.queue.peek().as_ref().and_then(|queue| queue.next(*self.repeat.peek()));
        self.go(to);
    }

    /// The song before, or this one from its start once it has gone on for a moment.
    fn back(self) {
        let to = self.queue.peek().as_ref().and_then(|queue| queue.before(*self.repeat.peek()));
        if to.is_none() || self.sound.peek().at > 3 {
            page::call("tune", &[json!("again")]);
        } else {
            self.go(to);
        }
    }

    fn change(mut self, how: impl FnOnce(&mut Queue)) {
        if let Some(queue) = self.queue.write().as_mut() {
            how(queue);
        }
    }

    fn stop(mut self) {
        self.queue.set(None);
        self.sound.set(Sound::default());
    }
}

fn random() -> u32 {
    // The last part of an ID is by chance.
    Id::new().0.as_u128() as u32
}

/// The player, in a corner for as long as something is on.
#[component]
pub fn Player() -> Element {
    let app = use_app();
    let tunes = use_context::<Tunes>();
    let playing = use_context::<Playing>().0;
    // A song or video from another site takes its turn.
    use_effect(move || {
        if playing.read().is_some() && tunes.queue.peek().is_some() {
            tunes.stop();
        }
    });
    let there = use_memo(move || tunes.queue.read().is_some());
    // How they like it, from the last time.
    use_effect(move || {
        let (mut shuffled, mut repeat, mut loud) = (tunes.shuffled, tunes.repeat, tunes.loud);
        if there() && let Some(note) = app.note("music") {
            let mut parts = note.split(' ');
            shuffled.set(parts.next() == Some("shuffled"));
            repeat.set(match parts.next() { Some("all") => Repeat::All, Some("one") => Repeat::One, _ => Repeat::Off });
            loud.set(parts.next().and_then(|loud| loud.parse().ok()).unwrap_or(100).min(100));
            if *shuffled.peek() {
                tunes.change(|queue| queue.shuffle(true, random));
            }
        }
    });
    if !there() {
        return rsx! {};
    }
    rsx! { Corner {} }
}

/// Keeps how they like it for the next time.
fn keep(tunes: Tunes) {
    let repeat = match *tunes.repeat.peek() { Repeat::Off => "off", Repeat::All => "all", Repeat::One => "one" };
    use_app().set_note("music", &format!("{} {repeat} {}", if *tunes.shuffled.peek() { "shuffled" } else { "ordered" }, tunes.loud.peek()));
}

#[component]
fn Corner() -> Element {
    let app = use_app();
    let tunes = use_context::<Tunes>();
    let mut sound = tunes.sound;
    let mut loud = tunes.loud;
    // The newest address of the song that is on, and what the sound comes from: it mustn't begin again when a file
    // gets a new address.
    let mut newest = use_signal(|| (String::new(), String::new()));
    let mut held = use_signal(|| (String::new(), String::new()));
    let mut cover = use_signal(|| (String::new(), String::new()));
    let addresses = use_context::<files::Addresses>();
    // How loud the page last said that it is, which it needn't be told.
    let mut heard = use_hook(|| CopyValue::new(None::<u32>));
    use_page("music", "music", move |news| match news["do"].as_str() {
        Some("ended") if *tunes.repeat.peek() == Repeat::One => page::call("tune", &[json!("again")]),
        Some("ended" | "next") => tunes.next(),
        Some("back") => tunes.back(),
        Some("stop") => tunes.stop(),
        Some("failed") => {
            // Its address was too old, or it can't be played.
            if newest.peek().0 == held.peek().0 && *newest.peek() != *held.peek() {
                held.set(newest.peek().clone());
            } else {
                sound.write().failed = true;
            }
        }
        _ => {
            let number = |what: &str| news[what].as_u64().unwrap_or_default() as u32;
            let now = Sound { on: news["on"] == true, at: number("at"), long: number("long"), failed: sound.peek().failed && news["on"] != true, fixed: news["loud"].is_null() };
            sound.set(now);
            if let Some(volume) = news["loud"].as_u64().map(|loud| loud as u32) {
                heard.set(Some(volume));
                if volume != *loud.peek() {
                    loud.set(volume);
                    keep(tunes);
                }
            }
        }
    });
    use_effect(move || {
        let loud = loud();
        if *heard.peek() != Some(loud) {
            page::call("tune", &[json!("loud"), json!(loud)]);
        }
    });
    // The song before mustn't go on under the name of the next, whose address may take a while or never come.
    use_effect(move || {
        let Some(media) = tunes.queue.read().as_ref().map(|queue| queue.now().track.file.media.clone()) else { return };
        if held.read().0 == media || addresses.known(&media).is_some() {
            return;
        }
        page::call("tune", &[json!("pause")]);
        spawn(async move {
            sleep(PATIENCE).await;
            let on = tunes.queue.peek().as_ref().is_some_and(|queue| queue.now().track.file.media == media);
            if on && held.peek().0 != media {
                sound.write().failed = true;
            }
        });
    });
    use_effect(move || {
        let _ = held.read();
        if let Some(queue) = tunes.queue.read().as_ref() {
            let song = queue.now();
            let (of, src) = cover();
            let pictures = if song.cover.as_ref().is_some_and(|cover| cover.media == of) { vec![json!({ "src": format!("{src}&size=thumb") })] } else { vec![] };
            page::call("tune", &[json!("about"), json!({ "title": song.track.title, "artist": song.track.artist, "album": song.record, "artwork": pictures })]);
        }
    });
    let Some(queue) = (tunes.queue)() else { return rsx! {} };
    let song = queue.now().clone();
    let (track, repeat) = (song.track, (tunes.repeat)());
    // A window of the app is there only for who is signed in.
    let inside = app.account().is_some();
    let words = rsx! { b { "{track.title}" } if !track.artist.is_empty() { small { "{track.artist}" } } };
    let covers = song.cover.map(|cover| cover.media);
    let src = Some(held().1).filter(|src| !src.is_empty());
    rsx! {
        section { class: "tunes", "aria-label": "Music",
            div { class: "row",
                if inside {
                    button { class: "what", r#type: "button", title: "What is playing", "aria-label": "What is playing: {track.title}", onclick: move |_| { let mut open = app.open; open.set(Some(Open::Music)); }, {words} }
                } else {
                    span { {words} }
                }
                button { class: "plain", r#type: "button", "aria-label": "The song before", title: "The song before", onclick: move |_| tunes.back(), Icon { name: "back" } }
                button { class: "plain next", r#type: "button", "aria-label": "The next song", title: "The next song", disabled: queue.next(repeat).is_none(), onclick: move |_| tunes.next(), Icon { name: "back" } }
                button { class: "plain", r#type: "button", "aria-label": "Stop the music", title: "Stop the music", onclick: move |_| tunes.stop(), Icon { name: "close" } }
            }
            // Lists of one, so that nothing of one song is taken for the next.
            for media in [track.file.media.clone()] {
                Address { key: "{media}", media: media.clone(), onsrc: move |src: String| {
                    newest.set((media.clone(), src.clone()));
                    if held.peek().0 != media {
                        let mut now = sound;
                        now.write().failed = false;
                        held.set((media.clone(), src));
                    }
                } }
            }
            for media in covers {
                Address { key: "{media}", media: media.clone(), onsrc: move |src| if cover.peek().0 != media { cover.set((media.clone(), src)) } }
            }
            audio { id: "music", src, controls: true, autoplay: true }
            if sound.read().failed {
                p { class: "quiet", role: "status", "This song can't be played." }
            }
        }
    }
}

/// Asks where a file can be fetched from.
#[component]
fn Address(media: String, onsrc: EventHandler<String>) -> Element {
    let src = files::use_src(media);
    use_effect(move || {
        if let Some(src) = src() {
            onsrc.call(src);
        }
    });
    rsx! {}
}

/// What plays, large, and what comes after it.
#[component]
pub fn NowPlaying() -> Element {
    let app = use_app();
    let tunes = use_context::<Tunes>();
    let (mut shuffled, mut repeat, mut loud) = (tunes.shuffled, tunes.repeat, tunes.loud);
    let mut open = app.open;
    let Some(queue) = (tunes.queue)() else {
        return rsx! { Dialog { title: "Now playing", onclose: move |()| open.set(None), p { class: "quiet", "Nothing is playing." } } };
    };
    let Song { track, record, cover, link, .. } = queue.now().clone();
    let (sound, how) = ((tunes.sound)(), repeat());
    let whole = if sound.long > 0 { sound.long } else { track.seconds };
    let (then, called) = match how {
        Repeat::Off => (Repeat::All, "Repeat: off"),
        Repeat::All => (Repeat::One, "Repeat: all"),
        Repeat::One => (Repeat::Off, "Repeat: this song"),
    };
    let (again, turn) = (if how == Repeat::One { "repeat-one" } else { "repeat" }, if sound.on { "pause" } else { "play" });
    let last = queue.songs.len() - 1;
    let coming: Vec<(usize, Song)> = queue.songs.iter().cloned().enumerate().skip(queue.at + 1).collect();
    rsx! {
        Dialog { title: "Now playing", onclose: move |()| open.set(None),
            div { class: "body now-playing",
                if let Some(cover) = cover {
                    Picture { file: cover, wide: 200, high: 200 }
                } else {
                    span { class: "picture covered", width: "120px", height: "120px", Icon { name: "note" } }
                }
                div { class: "what",
                    b { "{track.title}" }
                    if !track.artist.is_empty() { span { "{track.artist}" } }
                    if !record.is_empty() { small { class: "quiet", "{record}" } }
                }
                if sound.failed {
                    p { class: "quiet", role: "status", "This song can't be played." }
                } else {
                    div { class: "where",
                        span { {long(sound.at)} }
                        input { r#type: "range", "aria-label": "Where it is in the song", min: "0", max: "{whole.max(1)}", step: "1", value: "{sound.at}", disabled: whole == 0,
                            oninput: move |event| if let Ok(at) = event.value().parse::<u32>() { page::call("tune", &[json!("at"), json!(at)]) }
                        }
                        span { {long(whole)} }
                    }
                }
                div { class: "moves",
                    button { class: "plain", r#type: "button", "aria-label": "Shuffle", title: "Shuffle", "aria-pressed": if shuffled() { "true" } else { "false" },
                        onclick: move |_| {
                            let on = !shuffled();
                            shuffled.set(on);
                            tunes.change(|queue| queue.shuffle(on, random));
                            keep(tunes);
                        },
                        Icon { name: "shuffle" }
                    }
                    button { class: "plain", r#type: "button", "aria-label": "The song before", title: "The song before", onclick: move |_| tunes.back(), Icon { name: "back" } }
                    button { class: "main", r#type: "button", "data-focus": true, "aria-label": if sound.on { "Pause" } else { "Play" }, onclick: move |_| page::call("tune", &[json!("toggle")]), Icon { name: turn } }
                    button { class: "plain next", r#type: "button", "aria-label": "The next song", title: "The next song", disabled: queue.next(how).is_none(), onclick: move |_| tunes.next(), Icon { name: "back" } }
                    button { class: "plain", r#type: "button", "aria-label": "{called}", title: "{called}", "aria-pressed": if how == Repeat::Off { "false" } else { "true" },
                        onclick: move |_| { repeat.set(then); keep(tunes); },
                        Icon { name: again }
                    }
                }
                div { class: "where",
                    if !sound.fixed {
                        Icon { name: "volume" }
                        input { r#type: "range", "aria-label": "How loud it is for you", min: "0", max: "100", step: "5", value: "{loud}", oninput: move |event| if let Ok(new) = event.value().parse() { loud.set(new); keep(tunes); } }
                    }
                    if let Some(link) = link {
                        button { class: "plain", r#type: "button", title: "Copy a link to it", "aria-label": "Copy a link to {track.title}", onclick: move |_| { page::call("copy", &[json!(link)]); app.say("Copied."); }, Icon { name: "copy" } }
                    }
                }
                section { class: "queue", "aria-label": "Up next",
                    h3 { "Up next" }
                    if coming.is_empty() {
                        p { class: "quiet", if how == Repeat::Off { "Nothing after this song." } else { "From the start again." } }
                    }
                    ol {
                        for (at, song) in coming {
                            li { key: "{song.place}",
                                button { class: "song", r#type: "button", "aria-label": "Play {song.track.title}", onclick: move |_| tunes.go(Some(at)),
                                    b { "{song.track.title}" }
                                    small { "{song.track.artist}" if song.track.seconds > 0 { " {long(song.track.seconds)}" } }
                                }
                                button { class: "plain", r#type: "button", "aria-label": "Move {song.track.title} up", disabled: at == queue.at + 1, onclick: move |_| tunes.change(|queue| queue.swap(at, at - 1, shuffled())), Icon { name: "up" } }
                                button { class: "plain", r#type: "button", "aria-label": "Move {song.track.title} down", disabled: at == last, onclick: move |_| tunes.change(|queue| queue.swap(at, at + 1, shuffled())), Icon { name: "down" } }
                                button { class: "plain", r#type: "button", "aria-label": "Take {song.track.title} out", onclick: move |_| tunes.change(|queue| queue.remove(at)), Icon { name: "close" } }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(titles: &[&str], at: usize) -> Queue {
        let songs = titles.iter().enumerate().map(|(place, title)| Song { track: Track { title: (*title).into(), ..Track::default() }, record: String::new(), cover: None, link: None, place }).collect();
        Queue { songs, at }
    }

    fn titles(queue: &Queue) -> String {
        queue.songs.iter().map(|song| song.track.title.as_str()).collect()
    }

    #[test]
    fn one_song_after_the_other() {
        let mut list = queue(&["a", "b", "c", "d"], 1);
        assert_eq!((list.next(Repeat::Off), list.before(Repeat::Off)), (Some(2), Some(0)));
        list.at = 3;
        assert_eq!((list.next(Repeat::Off), list.next(Repeat::One), list.next(Repeat::All)), (None, None, Some(0)));
        list.at = 0;
        assert_eq!((list.before(Repeat::Off), list.before(Repeat::All)), (None, Some(3)));
    }

    #[test]
    fn shuffled_and_back() {
        let mut list = queue(&["a", "b", "c", "d"], 2);
        let mut numbers = [3, 1, 2].into_iter();
        list.shuffle(true, || numbers.next().unwrap_or(0));
        assert_eq!((titles(&list).as_str(), list.at), ("cbda", 0));
        list.at = 2;
        list.shuffle(false, || 0);
        assert_eq!((titles(&list).as_str(), list.at), ("abcd", 3));
    }

    #[test]
    fn what_comes_can_be_changed() {
        let mut list = queue(&["a", "b", "c", "d"], 1);
        list.swap(3, 2, false);
        assert_eq!(titles(&list), "abdc");
        // Not the one that is on, nor one that was.
        list.swap(2, 1, false);
        list.remove(1);
        assert_eq!(titles(&list), "abdc");
        list.remove(3);
        // It is their order now.
        list.shuffle(true, || 0);
        list.shuffle(false, || 0);
        assert_eq!((titles(&list).as_str(), list.at), ("abd", 1));
    }
}
