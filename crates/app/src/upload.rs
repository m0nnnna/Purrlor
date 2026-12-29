//! Files on their way up. The page holds them and sends them (`page.js`, `attach`); this knows how far each
//! is and asks the server where each may go.
use dioxus::prelude::*;
use purrlor_core::protocol::{Answer, Code, File, Id, MAX_FILES, Query};
use serde_json::{Value, json};

use crate::{host, page::{self, use_page}, state::{App, use_app}, words};

#[derive(Debug, Clone, PartialEq)]
pub struct Sending {
    pub key: u64,
    pub name: String,
    pub size: u64,
    pub sent: u64,
    pub file: Option<File>,
    pub failed: Option<String>,
}

fn why(code: Code) -> &'static str {
    match code {
        Code::TooLarge => "Too large for this server.",
        Code::BadRequest => "That kind of picture can't be taken, or it is damaged.",
        code => words::why(code),
    }
}

/// Changes the one with this key, if it is still there.
fn change(mut list: Signal<Vec<Sending>>, key: u64, work: impl FnOnce(&mut Sending)) {
    if let Some(one) = list.write().iter_mut().find(|one| one.key == key) {
        work(one);
    }
}

async fn start(app: App, list: Signal<Vec<Sending>>, key: u64, size: u64, claim: (u64, u64)) {
    let upload = Id::new();
    let Some(client) = app.now() else { return };
    match client.get(Query::Upload { upload, size }).await {
        Ok(Answer::Upload { query }) => {
            let (width, height) = claim;
            let url = format!("{}/api/v1/media?upload={upload}&size={size}&width={width}&height={height}&{query}", host::origin());
            page::call("upload", &[json!(key), json!(url)]);
        }
        Err(code) => change(list, key, |one| one.failed = Some(why(code).into())),
        _ => {}
    }
}

/// Takes the files that are dropped on or pasted into the element with this ID, or picked for it.
pub fn use_uploads(element: String, most: usize) -> Signal<Vec<Sending>> {
    let app = use_app();
    let mut list: Signal<Vec<Sending>> = use_signal(Vec::new);
    use_page("attach", element, move |news| {
        if let Some(added) = news["add"].as_array() {
            for one in added {
                let Some(key) = one["key"].as_u64() else { continue };
                if list.peek().len() >= most.min(MAX_FILES) {
                    app.say_bad(format!("At most {} at a time.", most.min(MAX_FILES)));
                    page::call("unpick", &[json!(key)]);
                    continue;
                }
                let size = one["size"].as_u64().unwrap_or(0);
                let name = one["name"].as_str().unwrap_or("").to_owned();
                if size == 0 {
                    app.say_bad(format!("{name} is empty."));
                    continue;
                }
                list.write().push(Sending { key, name, size, sent: 0, file: None, failed: None });
                let claim = (one["width"].as_u64().unwrap_or(0), one["height"].as_u64().unwrap_or(0));
                spawn(start(app, list, key, size, claim));
            }
            return;
        }
        let Some(key) = news["key"].as_u64() else { return };
        if let Some(sent) = news["sent"].as_u64() {
            change(list, key, |one| one.sent = sent);
        } else if news["done"].is_object() {
            let file: Option<File> = serde_json::from_value(news["done"].clone()).ok();
            change(list, key, |one| one.file = file.map(|file| File { name: one.name.clone(), ..file }));
        } else if news["failed"].is_string() {
            let code: Code = serde_json::from_value(Value::clone(&news["failed"])).unwrap_or(Code::ServerError);
            change(list, key, |one| one.failed = Some(why(code).into()));
        }
    });
    list
}
