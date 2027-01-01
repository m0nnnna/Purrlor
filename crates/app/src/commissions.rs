//! What an artist takes, for how much, and what they are working on. Purrlor takes no payments.
use std::rc::Rc;

use dioxus::prelude::*;
use purrlor_core::{Status, protocol::{
    Action, Commission, Id, MAX_CAPTION, MAX_JOBS, MAX_LINE_LENGTH, MAX_OFFER, MAX_OFFER_ABOUT, MAX_OFFERS, MAX_PLACES, MAX_PRICE, MAX_STAGE, MAX_STAGES, Offer, Page, PageBlock, Person, Profile, Taking,
}};

use crate::{
    builder::{Arriving, Choose, Got, Line, Parts, change}, dms, files::{self, Picture}, order::{Moved, Order}, profile::ask, social::{called, handle, home, use_social},
    state::{App, Open, use_app}, themed::{CopyLink, OFFERS, On, spot, use_point}, ui::{Dialog, Field, Icon, Pick, Switch},
};

/// What a request may say, in characters.
const MAX_REQUEST: i64 = 2000;

/// The steps to begin with.
pub fn first_stages() -> Vec<String> {
    ["Waiting", "Sketch", "Colour", "Done"].map(str::to_owned).to_vec()
}

const fn name_of(taking: Taking) -> &'static str {
    match taking {
        Taking::Open => "Open",
        Taking::Waitlist => "Waitlist",
        Taking::Closed => "Closed",
    }
}

/// Whether the owner of this page takes commissions, if it says anything about them.
pub fn taking(page: &Page) -> Option<Taking> {
    page.0.iter().find_map(|block| if let PageBlock::Commissions { taking, .. } = block { Some(*taking) } else { None })
}

#[component]
pub fn Sign(taking: Taking) -> Element {
    rsx! { span { class: "taking", "data-at": name_of(taking), "Commissions: {name_of(taking).to_lowercase()}" } }
}

/// The profile of the page this is on, as it was last seen.
fn known(owner: Id) -> Option<Rc<Profile>> {
    use_social().profiles.read().iter().find(|known| known.profile.person.account == owner).map(|known| known.profile.clone())
}

#[component]
pub fn Commissions(taking: Taking, note: String, offers: Vec<Offer>, stages: Vec<String>, jobs: Vec<Commission>) -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    let on = use_context::<Signal<On>>();
    let mut asking = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let about = on();
    let owner = about.owner;
    let point = use_point(OFFERS, {
        let offers = offers.clone();
        move |key, _| offers.iter().any(|offer| offer.name == key)
    });
    let profile = known(owner);
    if about.visiting {
        return rsx! { p { class: "quiet", "Sign in to see commission status, prices and the queue." } };
    }
    let online = (app.status)() == Status::Online;
    // Done, and then the page as it is now.
    let again = {
        let name = handle(&about.name, &home(app));
        use_callback(move |action: Action| {
            let name = name.clone();
            spawn(async move {
                busy.set(true);
                if app.settle(action).await {
                    let _ = ask(app, social, addresses, name).await;
                }
                busy.set(false);
            });
        })
    };
    // The whole page goes each time, as the server has it.
    let set = use_callback({
        let profile = profile.clone();
        move |(now, said): (Option<Taking>, Option<String>)| {
            let Some(mut page) = profile.as_ref().map(|profile| profile.page.clone()) else { return };
            for block in &mut page.0 {
                if let PageBlock::Commissions { taking, note, .. } = block {
                    *taking = now.unwrap_or(*taking);
                    if let Some(said) = &said {
                        *note = said.trim().chars().take(MAX_CAPTION).collect();
                    }
                }
            }
            again.call(Action::ProfileChange { display: None, bio: None, color: None, avatar: None, banner: None, page: Some(page), style: None, plain: false });
        }
    });
    let me = app.account().map(|account| account.id);
    let nothing = offers.is_empty() && jobs.is_empty() && taking == Taking::Closed && note.is_empty();
    rsx! {
        p { Sign { taking } if !note.is_empty() { " {note}" } }
        if about.own && !about.trying {
            div { class: "places", role: "group", "aria-label": "Commission status",
                for one in [Taking::Open, Taking::Waitlist, Taking::Closed] {
                    button { key: "{name_of(one)}", r#type: "button", disabled: busy() || !online, "aria-pressed": if one == taking { "true" } else { "false" }, onclick: move |_| set.call((Some(one), None)), {name_of(one)} }
                }
            }
            input { "aria-label": "Status note", placeholder: "A note: “2 places, back in March”", maxlength: MAX_CAPTION as i64, value: "{note}", disabled: !online,
                onchange: move |event| set.call((None, Some(event.value()))) }
            button { class: "wide", r#type: "button", onclick: move |_| app.show(Open::EditPage), "Edit price sheet and queue" }
            p { class: "quiet", "Purrlor takes no payments. Add your Ko-fi or PayPal as a link on your page." }
        } else if !about.own {
            button { class: "main", r#type: "button", disabled: taking == Taking::Closed || !online || about.trying, title: if taking == Taking::Closed { "Commissions are closed" }, onclick: move |_| asking.set(true), "Request a commission" }
            if let Some(profile) = profile.filter(|_| !about.trying) {
                Switch { label: "Tell me when commissions open", on: profile.waiting, disabled: busy() || !online, onchange: move |on| again.call(Action::CommissionWait { account: owner, on }) }
            }
        }
        if !offers.is_empty() {
            ul { class: "offers",
                for (at, offer) in offers.iter().cloned().enumerate() {
                    li { key: "{at}", "data-spot": spot(OFFERS, &offer.name), "data-linked": if point() == Some(offer.name.clone()) { "true" },
                        if let Some(file) = offer.example {
                            button { class: "view", r#type: "button", "aria-label": "Show the example for {offer.name}", onclick: { let file = file.clone(); move |_| app.show(Open::View(file.clone())) }, Picture { file: file.clone(), wide: 300, high: 200 } }
                        }
                        span { class: "row",
                            b { "{offer.name}" }
                            CopyLink { what: OFFERS, of: offer.name.clone(), called: offer.name.clone() }
                        }
                        span { class: "price", "{offer.price}" }
                        if !offer.about.is_empty() {
                            p { class: "words", "{offer.about}" }
                        }
                        if offer.places > 0 {
                            small { "{offer.free} of {offer.places} open" }
                        }
                    }
                }
            }
        }
        if !jobs.is_empty() {
            ul { class: "jobs", "aria-label": "Queue",
                for job in jobs {
                    li { key: "{job.id}",
                        b { "{job.title}" }
                        small {
                            match &job.client {
                                Some(client) if job.agreed => called(client),
                                // Only the two of them see who it is.
                                Some(client) => format!("{} (others see “Client”)", called(client)),
                                None => "Client".to_owned(),
                            }
                        }
                        p { class: "stages", role: "img", "aria-label": format!("Stage: {}", stages.get(usize::from(job.stage)).map_or("", String::as_str)),
                            for (at, stage) in stages.iter().enumerate() {
                                span { key: "{at}", "data-at": match at.cmp(&job.stage.into()) { std::cmp::Ordering::Less => "done", std::cmp::Ordering::Equal => "now", std::cmp::Ordering::Greater => "later" }, "{stage}" }
                            }
                        }
                        if !about.trying && !about.own && job.client.is_some() && job.client.as_ref().map(|client| client.account) == me {
                            Switch { label: "Show my name on this", on: job.agreed, disabled: busy() || !online, onchange: move |agree| again.call(Action::CommissionAgree { account: owner, commission: job.id, title: job.title.clone(), agree }) }
                        }
                    }
                }
            }
        }
        if nothing && !about.own {
            p { class: "quiet", "Nothing here yet." }
        }
        if asking() {
            Request { owner, name: about.name.clone(), offers, onclose: move |()| asking.set(false) }
        }
    }
}

/// What the request says, as a message.
fn request(offer: Option<&Offer>, budget: &str, about: &str, references: &str) -> String {
    let mut all = vec!["Commission request".to_owned()];
    all.extend(offer.map(|offer| format!("Type: {} ({})", offer.name, offer.price)));
    all.extend([("Budget", budget), ("Description", about), ("References", references)].into_iter().filter(|(_, said)| !said.trim().is_empty()).map(|(what, said)| format!("{what}: {}", said.trim())));
    all.join("\n")
}

/// A form whose answers go to the artist as a direct message.
#[component]
fn Request(owner: Id, name: String, offers: Vec<Offer>, onclose: EventHandler<()>) -> Element {
    let app = use_app();
    let mut at = use_signal(|| 0_usize);
    let mut about = use_signal(String::new);
    let (references, budget) = (use_signal(String::new), use_signal(String::new));
    let mut busy = use_signal(|| false);
    let who = handle(&name, &home(app));
    let names = offers.iter().enumerate().map(|(at, offer)| (at.to_string(), format!("{} · {}", offer.name, offer.price))).collect::<Vec<_>>();
    let send = move |event: FormEvent| {
        event.prevent_default();
        if busy() || about.peek().trim().is_empty() {
            return;
        }
        busy.set(true);
        let text = request(offers.get(*at.peek()), &budget.peek(), &about.peek(), &references.peek());
        // The page this is on goes as soon as the DM is there.
        dioxus::core::spawn_forever(async move {
            if !send_to(app, owner, text).await {
                busy.set(false);
            }
        });
    };
    rsx! {
        Dialog { title: "Request a commission", onclose: move |()| onclose.call(()),
            form { class: "body", onsubmit: send,
                if !names.is_empty() {
                    Pick { label: "Type", at: at().to_string(), options: names, onpick: move |new: String| at.set(new.parse().unwrap_or(0)) }
                }
                div { class: "field",
                    label { r#for: "request-about", "What would you like?" }
                    textarea { id: "request-about", rows: 5, maxlength: MAX_REQUEST, "data-focus": "true", oninput: move |event| about.set(event.value()) }
                }
                Field { label: "References (optional)", value: references, most: 500, placeholder: "Links to pictures or a ref sheet" }
                Field { label: "Budget (optional)", value: budget, most: 40 }
                p { class: "quiet", "This goes to @{who} as an encrypted message. Purrlor takes no payments: they tell you how to pay." }
                button { class: "main", disabled: busy() || about.read().trim().is_empty(), "Send request" }
            }
        }
    }
}

async fn send_to(app: App, owner: Id, text: String) -> bool {
    if !dms::write_to(app, vec![owner]).await {
        return false;
    }
    let pair = app.look(|store| store.dms()).into_iter().find(|(space, _)| space.dm.as_ref().is_some_and(|dm| dm.pair && dm.people.iter().any(|one| one.id == owner)));
    let Some((space, badge)) = pair else { return false };
    app.act(Action::MessageSend { space: space.id, channel: badge.channel.id, message: Id::new(), text, reply: None, thread: None, poll: None, files: vec![], secret: None, nsfw: false });
    true
}

// --- Changing them ------------------------------------------------------------------------------------------

/// What of it can't be saved.
pub fn wrong_with(offers: &[Offer], jobs: &[Commission]) -> Option<String> {
    if offers.len() > MAX_OFFERS || jobs.len() > MAX_JOBS {
        return Some(format!("{MAX_OFFERS} types and {MAX_JOBS} commissions fit at most."));
    }
    offers.iter().any(|offer| offer.name.is_empty() || offer.price.is_empty()).then(|| "Each type of commission needs a name and a price.".into())
}

/// As it is saved.
pub fn tidy(note: &mut String, offers: &mut Vec<Offer>, stages: &mut Vec<String>, jobs: &mut Vec<Commission>) {
    *note = note.trim().to_owned();
    for offer in offers.iter_mut() {
        (offer.name, offer.price, offer.about) = (offer.name.trim().into(), offer.price.trim().into(), offer.about.trim().into());
    }
    offers.retain(|offer| !offer.name.is_empty() || !offer.price.is_empty() || !offer.about.is_empty() || offer.example.is_some());
    if stages.is_empty() {
        *stages = first_stages();
    }
    for job in jobs.iter_mut() {
        job.title = job.title.trim().into();
        job.stage = job.stage.min(stages.len() as u8 - 1);
    }
    jobs.retain(|job| !job.title.is_empty());
}

struct Inside<'a> {
    taking: &'a mut Taking,
    note: &'a mut String,
    offers: &'a mut Vec<Offer>,
    stages: &'a mut Vec<String>,
    jobs: &'a mut Vec<Commission>,
}

fn inside(parts: Parts, id: u32, work: impl FnOnce(Inside)) {
    change(parts, id, |block| if let PageBlock::Commissions { taking, note, offers, stages, jobs, .. } = block { work(Inside { taking, note, offers, stages, jobs }) });
}

#[component]
pub fn EditCommissions(id: u32, parts: Parts, taking: Taking, note: String, offers: Vec<Offer>, stages: Vec<String>, jobs: Vec<Commission>) -> Element {
    let field = |name: &str| format!("part-{id}-{name}");
    let (many, more) = (offers.len(), jobs.len());
    // As with albums: an example may be on its way while another type is added.
    let removed = use_signal(|| 0);
    let lines = stages.join("\n");
    let moved = use_context::<Moved>().times(id);
    rsx! {
        Pick { label: "Commissions are", at: name_of(taking), options: [Taking::Open, Taking::Waitlist, Taking::Closed].map(|one| (name_of(one).to_owned(), name_of(one).to_lowercase())).to_vec(),
            onpick: move |new: String| inside(parts, id, |it| *it.taking = Taking::ALL.iter().copied().find(|one| name_of(*one) == new).unwrap_or_default()) }
        Line { id: field("note"), label: "A note", value: note, most: MAX_CAPTION, oninput: move |new| inside(parts, id, |it| *it.note = new) }
        h4 { "Price sheet" }
        for (at, offer) in offers.into_iter().enumerate() {
            section { key: "{moved}-{removed}-{at}", class: "album", "data-drag": "offer-{id}", "data-id": "0/{at}", OneOffer { id, parts, at, offer, removed, many } }
        }
        if many < MAX_OFFERS {
            button { class: "link", r#type: "button", onclick: move |_| inside(parts, id, |it| it.offers.push(Offer::default())), "Add a type" }
        }
        h4 { "Queue" }
        Line { id: field("stages"), label: "Stages in order, one on each line", value: lines, long: true,
            oninput: move |new: String| inside(parts, id, |it| *it.stages = new.lines().map(|stage| stage.trim().chars().take(MAX_STAGE).collect::<String>()).filter(|stage| !stage.is_empty()).take(MAX_STAGES).collect()) }
        for (at, job) in jobs.into_iter().enumerate() {
            section { key: "{moved}-{more}-{at}", class: "album", "data-drag": "job-{id}", "data-id": "0/{at}", OneJob { id, parts, at, job, stages: stages.clone(), many: more } }
        }
        if more < MAX_JOBS {
            button { class: "link", r#type: "button", onclick: move |_| inside(parts, id, |it| it.jobs.push(Commission { id: Id::new(), title: String::new(), stage: 0, client: None, agreed: false })), "Add a commission" }
        }
    }
}

#[component]
fn OneOffer(id: u32, parts: Parts, at: usize, offer: Offer, removed: Signal<u32>, many: usize) -> Element {
    let mut removed = removed;
    let arriving = use_context::<Arriving>();
    let field = |name: &str| format!("part-{id}-offer-{at}-{name}");
    let with = move |work: &dyn Fn(&mut Offer)| inside(parts, id, |it| if let Some(offer) = it.offers.get_mut(at) { work(offer) });
    let count = |text: &str| text.trim().parse::<u32>().unwrap_or(0).min(MAX_PLACES.into()) as u8;
    let places = offer.places;
    rsx! {
        div { class: "link-row",
            Line { id: field("name"), label: "Type", value: offer.name, most: MAX_OFFER, oninput: move |new: String| with(&|offer| offer.name = new.chars().take(MAX_OFFER).collect()) }
            Line { id: field("price"), label: "Price", value: offer.price, most: MAX_PRICE, oninput: move |new: String| with(&|offer| offer.price = new.chars().take(MAX_PRICE).collect()) }
            Order { parts, part: id, kind: "offer", at: (0, at), all: vec![many], name: "type {at + 1}" }
        }
        Line { id: field("about"), label: "About it", value: offer.about, long: true, most: MAX_OFFER_ABOUT, oninput: move |new: String| with(&|offer| offer.about.clone_from(&new)) }
        div { class: "link-row",
            Line { id: field("places"), label: "Places", value: if places > 0 { places.to_string() } else { String::new() },
                oninput: move |new: String| with(&|offer| {
                    // All are free until it is said how many are.
                    let all = offer.free == offer.places;
                    offer.places = count(&new);
                    offer.free = if all { offer.places } else { offer.free.min(offer.places) };
                }) }
            if places > 0 {
                Pick { label: "Of those open", at: offer.free.to_string(), options: (0..=places).map(|free| (free.to_string(), free.to_string())).collect::<Vec<_>>(), onpick: move |new: String| with(&|offer| offer.free = count(&new).min(offer.places)) }
            }
        }
        div { class: "row",
            if let Some(example) = offer.example.clone() {
                Picture { key: "{example.media}", file: example, wide: 90, high: 60 }
            }
            Choose { id: "offer", element: field("example"), label: "Choose an example", onpicked: move |got: Got| with(&|offer| offer.example = Some(got.file.clone())) }
            if offer.example.is_some() {
                button { class: "link", r#type: "button", onclick: move |_| with(&|offer| offer.example = None), "No example" }
            }
            button { class: "link", r#type: "button", disabled: arriving.is_for(id), onclick: move |_| { removed += 1; inside(parts, id, |it| drop(it.offers.remove(at))); }, "Remove this type" }
        }
    }
}

#[component]
fn OneJob(id: u32, parts: Parts, at: usize, job: Commission, stages: Vec<String>, many: usize) -> Element {
    let app = use_app();
    let social = use_social();
    let addresses = use_context::<files::Addresses>();
    use_effect(move || {
        if (app.status)() == Status::Online && social.follows.read().is_none() {
            social.load_follows(app, addresses);
        }
    });
    let with = move |work: &dyn Fn(&mut Commission)| inside(parts, id, |it| if let Some(job) = it.jobs.get_mut(at) { work(job) });
    // Whoever it is for, and those the artist follows.
    let mut people: Vec<Person> = job.client.iter().cloned().collect();
    people.extend(social.follows.read().iter().flat_map(|follows| &follows.people).filter(|one| job.client.as_ref().is_none_or(|client| client.account != one.account)).cloned());
    let home = home(app);
    let mut names = vec![(String::new(), "Not named".to_owned())];
    names.extend(people.iter().map(|person| (person.account.to_string(), format!("{} @{}", called(person), handle(&person.name, &home)))));
    rsx! {
        div { class: "link-row",
            Line { id: "part-{id}-job-{at}", label: "What", value: job.title, most: MAX_LINE_LENGTH, oninput: move |new: String| with(&|job| job.title.clone_from(&new)) }
            button { class: "plain", r#type: "button", "aria-label": "Remove this commission", title: "Remove this commission", onclick: move |_| inside(parts, id, |it| drop(it.jobs.remove(at))), Icon { name: "close" } }
            Order { parts, part: id, kind: "job", at: (0, at), all: vec![many], name: "commission {at + 1}" }
        }
        div { class: "link-row",
            Pick { label: "Stage", at: job.stage.to_string(), options: stages.into_iter().enumerate().map(|(at, stage)| (at.to_string(), stage)).collect::<Vec<_>>(), onpick: move |new: String| with(&|job| job.stage = new.parse().unwrap_or(0)) }
            Pick { label: "Client", at: job.client.map(|client| client.account.to_string()).unwrap_or_default(), options: names, onpick: move |new: String| with(&|job| job.client = people.iter().find(|person| person.account.to_string() == new).cloned()) }
        }
        p { class: "quiet", "Others see “Client” until the client agrees to be named." }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_says_what_was_filled_in() {
        let offer = Offer { name: "Icon".into(), price: "$20".into(), ..Offer::default() };
        assert_eq!(request(Some(&offer), "", " Two cats ", "https://a.example"), "Commission request\nType: Icon ($20)\nDescription: Two cats\nReferences: https://a.example");
    }

    #[test]
    fn empty_rows_go_and_stages_stay_within_what_there_is() {
        let job = |title: &str, stage| Commission { id: Id::new(), title: title.into(), stage, client: None, agreed: false };
        let (mut note, mut offers, mut stages, mut jobs) = (" hi ".to_owned(), vec![Offer::default(), Offer { name: "Icon ".into(), ..Offer::default() }], vec!["One".to_owned()], vec![job(" ", 0), job("Cat", 3)]);
        tidy(&mut note, &mut offers, &mut stages, &mut jobs);
        assert_eq!((&*note, offers.len(), jobs.len(), jobs[0].stage), ("hi", 1, 1, 0));
        assert!(wrong_with(&offers, &jobs).is_some());
        offers[0].price = "5".into();
        assert!(wrong_with(&offers, &jobs).is_none());
    }
}
