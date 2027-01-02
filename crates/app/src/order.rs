//! Putting what is in a part of one's page in another order: by its buttons, by Alt and the arrow keys, or by dragging
//! it. A song, or a picture, also goes from one album into another.
use std::collections::BTreeMap;

use dioxus::prelude::*;
use purrlor_core::protocol::PageBlock;
use serde_json::{Value, json};

use crate::{builder::{Arriving, Parts, change}, page::{self, use_page}, ui::Icon};

/// Where one thing is: in which of a part's lists, and where in it.
type Spot = (usize, usize);

/// How often things were moved in each part. It is in their keys: fields are filled once, so they are made anew.
#[derive(Clone, Copy)]
pub struct Moved(Signal<BTreeMap<u32, u32>>);

impl Moved {
    pub fn times(self, part: u32) -> u32 {
        self.0.read().get(&part).copied().unwrap_or(0)
    }
}

/// Takes one out and puts it in elsewhere. `to` is counted with it gone.
fn put<T>(mut lists: Vec<&mut Vec<T>>, from: Spot, to: Spot) {
    if to.0 < lists.len() && lists.get(from.0).is_some_and(|list| from.1 < list.len()) {
        let one = lists[from.0].remove(from.1);
        let at = to.1.min(lists[to.0].len());
        lists[to.0].insert(at, one);
    }
}

fn arrange(block: &mut PageBlock, kind: &str, from: Spot, to: Spot) {
    match (block, kind) {
        (PageBlock::Links { links, .. }, "link") => put(vec![links], from, to),
        (PageBlock::Gallery { albums, .. }, "album") => put(vec![albums], from, to),
        (PageBlock::Gallery { albums, .. }, "piece") => put(albums.iter_mut().map(|album| &mut album.pieces).collect(), from, to),
        (PageBlock::Music { records, .. }, "record") => put(vec![records], from, to),
        (PageBlock::Music { records, .. }, "song") => put(records.iter_mut().map(|record| &mut record.tracks).collect(), from, to),
        (PageBlock::Friends { people, .. }, "friend") => put(vec![people], from, to),
        (PageBlock::Spaces { spaces, .. }, "space") => put(vec![spaces], from, to),
        (PageBlock::Videos { lists, .. }, "list") => put(vec![lists], from, to),
        (PageBlock::Videos { lists, .. }, "video") => put(lists.iter_mut().map(|list| &mut list.posts).collect(), from, to),
        (PageBlock::Commissions { offers, .. }, "offer") => put(vec![offers], from, to),
        (PageBlock::Commissions { jobs, .. }, "job") => put(vec![jobs], from, to),
        _ => {}
    }
}

/// How many are in each of a part's lists of one kind.
fn counted(block: &PageBlock, kind: &str) -> Vec<usize> {
    match (block, kind) {
        (PageBlock::Links { links, .. }, "link") => vec![links.len()],
        (PageBlock::Gallery { albums, .. }, "album") => vec![albums.len()],
        (PageBlock::Gallery { albums, .. }, "piece") => albums.iter().map(|album| album.pieces.len()).collect(),
        (PageBlock::Music { records, .. }, "record") => vec![records.len()],
        (PageBlock::Music { records, .. }, "song") => records.iter().map(|record| record.tracks.len()).collect(),
        (PageBlock::Friends { people, .. }, "friend") => vec![people.len()],
        (PageBlock::Spaces { spaces, .. }, "space") => vec![spaces.len()],
        (PageBlock::Videos { lists, .. }, "list") => vec![lists.len()],
        (PageBlock::Videos { lists, .. }, "video") => lists.iter().map(|list| list.posts.len()).collect(),
        (PageBlock::Commissions { offers, .. }, "offer") => vec![offers.len()],
        (PageBlock::Commissions { jobs, .. }, "job") => vec![jobs.len()],
        _ => vec![],
    }
}

/// The place before or after one. Past an end of a list is the next list, for what may be in any.
fn beside(counts: &[usize], kind: &str, (list, at): Spot, on: bool) -> Option<Spot> {
    let crosses = matches!(kind, "song" | "piece");
    if on {
        if at + 1 < counts.get(list).copied()? { Some((list, at + 1)) } else { (crosses && list + 1 < counts.len()).then_some((list + 1, 0)) }
    } else if at > 0 {
        Some((list, at - 1))
    } else {
        list.checked_sub(1).filter(|_| crosses).map(|list| (list, counts[list]))
    }
}

/// Where something let go of before, after or in another belongs.
fn dropped(from: Spot, to: Spot, place: &str) -> Spot {
    let at = if place == "in" { usize::MAX } else { to.1 + usize::from(place == "after") };
    (to.0, if from.0 == to.0 && at != usize::MAX && at > from.1 { at - 1 } else { at })
}

fn element(kind: &str, part: u32, (list, at): Spot, on: bool) -> String {
    format!("{kind}-{part}-{list}-{at}-{}", if on { "down" } else { "up" })
}

fn counts(parts: Parts, part: u32, kind: &str) -> Vec<usize> {
    parts.peek().iter().find(|(there, _)| *there == part).map(|(_, block)| counted(block, kind)).unwrap_or_default()
}

/// Moves it, and keeps the focus on the button that did, or its other one at an end. `on` is which button that was.
fn shift(parts: Parts, moved: Moved, part: u32, kind: &str, from: Spot, to: Spot, on: bool) {
    let all = counts(parts, part, kind);
    let Some(there) = all.get(to.0) else { return };
    let to = (to.0, to.1.min(there - usize::from(from.0 == to.0 && *there > 0)));
    if from == to {
        return;
    }
    change(parts, part, |block| arrange(block, kind, from, to));
    let Moved(mut moved) = moved;
    *moved.write().entry(part).or_default() += 1;
    page::call("follow", &[json!(element(kind, part, to, on)), json!(element(kind, part, to, !on))]);
}

/// Hears of what is dragged, or moved by keys, in the element with this id. It is for everything inside.
pub fn use_order(parts: Parts, within: &'static str) {
    let moved = use_context_provider(|| Moved(Signal::new(BTreeMap::new())));
    let arriving = use_context::<Arriving>();
    use_page("sort", within, move |news: Value| {
        let spot = |what: &str| news[what].as_str().and_then(|at| at.split_once('/')).and_then(|(list, at)| Some((list.parse().ok()?, at.parse().ok()?)));
        let Some((kind, part)) = news["kind"].as_str().and_then(|kind| kind.split_once('-')).and_then(|(kind, part)| Some((kind, part.parse::<u32>().ok()?))) else { return };
        let Some(from) = spot("id") else { return };
        if arriving.is_for(part) {
            return;
        }
        if let Some(on) = news["on"].as_bool() {
            if let Some(to) = beside(&counts(parts, part, kind), kind, from, on) {
                shift(parts, moved, part, kind, from, to, on);
            }
        } else if let Some(to) = spot("to") {
            shift(parts, moved, part, kind, from, dropped(from, to, news["place"].as_str().unwrap_or_default()), true);
        }
    });
}

/// Into another of the part's lists, at its end.
pub fn into(parts: Parts, moved: Moved, part: u32, kind: &str, from: Spot, list: usize) {
    shift(parts, moved, part, kind, from, (list, usize::MAX), true);
}

/// What one thing is dragged by, and its buttons. `all` is how many are in each list. The element around it has
/// `data-drag`, its kind and part, and `data-id`, where it is.
#[component]
pub fn Order(parts: Parts, part: u32, kind: &'static str, at: Spot, all: Vec<usize>, name: String) -> Element {
    let moved = use_context::<Moved>();
    let busy = use_context::<Arriving>().is_for(part);
    if all.iter().sum::<usize>() < 2 && !(matches!(kind, "song" | "piece") && all.len() > 1) {
        return rsx! {};
    }
    rsx! {
        span { class: "order",
            span { class: "grip", "data-handle": if !busy { "true" }, title: "Drag to move", "aria-hidden": "true", Icon { name: "grip" } }
            for (on, icon, way) in [(false, "up", "up"), (true, "down", "down")] {
                button { key: "{way}", id: element(kind, part, at, on), class: "plain", r#type: "button", title: "Move {way}", "aria-label": "Move {name} {way}", "aria-keyshortcuts": if on { "Alt+ArrowDown" } else { "Alt+ArrowUp" },
                    disabled: busy || beside(&all, kind, at, on).is_none(),
                    onclick: move |_| if let Some(to) = beside(&counts(parts, part, kind), kind, at, on) { shift(parts, moved, part, kind, at, to, on) },
                    Icon { name: icon }
                }
            }
        }
    }
}

/// Those that were ticked, in their order. The ticking itself is elsewhere.
#[component]
pub fn InOrder(parts: Parts, part: u32, kind: &'static str, #[props(default)] list: usize, names: Vec<String>) -> Element {
    if names.len() < 2 {
        return rsx! {};
    }
    let mut all = vec![0; list];
    all.push(names.len());
    rsx! {
        ol { class: "in-order", "aria-label": "In this order",
            for (at, name) in names.into_iter().enumerate() {
                li { key: "{at}", "data-drag": "{kind}-{part}", "data-id": "{list}/{at}",
                    span { "{name}" }
                    Order { parts, part, kind, at: (list, at), all: all.clone(), name }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use purrlor_core::protocol::{File, Record, Side, Track};

    use super::*;

    fn music(records: &[&[&str]]) -> PageBlock {
        let track = |title: &&str| Track { title: (*title).into(), file: File::default(), artist: String::new(), seconds: 0 };
        PageBlock::Music { title: String::new(), side: Side::Left, records: records.iter().map(|songs| Record { title: String::new(), year: None, about: String::new(), cover: None, tracks: songs.iter().map(track).collect() }).collect() }
    }

    fn songs(block: &PageBlock) -> Vec<String> {
        let PageBlock::Music { records, .. } = block else { panic!() };
        records.iter().map(|record| record.tracks.iter().map(|track| &*track.title).collect()).collect()
    }

    #[test]
    fn songs_go_from_album_to_album() {
        let mut block = music(&[&["a", "b"], &["c"]]);
        let all = counted(&block, "song");
        assert_eq!(all, [2, 1]);
        assert_eq!(beside(&all, "song", (0, 0), false), None);
        assert_eq!(beside(&all, "song", (0, 1), true), Some((1, 0)));
        assert_eq!(beside(&all, "song", (1, 0), false), Some((0, 2)));
        assert_eq!(beside(&all, "song", (1, 0), true), None);
        assert_eq!(beside(&all, "video", (0, 1), true), None);
        arrange(&mut block, "song", (0, 1), (1, 0));
        assert_eq!(songs(&block), ["a", "bc"]);
        arrange(&mut block, "record", (0, 0), (0, 1));
        assert_eq!(songs(&block), ["bc", "a"]);
        // What isn't there any more stays as it is.
        arrange(&mut block, "song", (1, 4), (0, 0));
        arrange(&mut block, "song", (0, 0), (7, 0));
        assert_eq!(songs(&block), ["bc", "a"]);
    }

    #[test]
    fn what_is_let_go_of_lands_beside_the_other() {
        assert_eq!(dropped((0, 0), (0, 2), "before"), (0, 1));
        assert_eq!(dropped((0, 0), (0, 2), "after"), (0, 2));
        assert_eq!(dropped((0, 2), (0, 0), "after"), (0, 1));
        assert_eq!(dropped((0, 2), (1, 0), "after"), (1, 1));
        assert_eq!(dropped((0, 2), (1, 0), "in"), (1, usize::MAX));
    }
}
