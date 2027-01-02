//! Runs what is in `web/page.js`, in a browser and in the desktop app's page.
use dioxus::prelude::*;
use serde_json::Value;

pub use here::{Listening, call};

/// Listens to something in the page for as long as this component is there. It starts once the component is on
/// the screen, so `about` can be the ID of an element of its own.
pub fn use_page(what: &'static str, about: impl Into<String>, on: impl FnMut(Value) + 'static) {
    let about = use_hook(|| about.into());
    let on = use_callback(on);
    use_effect(move || {
        let about = about.clone();
        // Dropped with the component, and what listens with it.
        spawn(async move {
            let mut listening = Listening::new(what, &about);
            while let Some(news) = listening.next().await {
                on.call(news);
            }
        });
    });
}

/// A box to write in has come, with its text in it already: as high as that, and ready for more at its end.
pub fn opened(id: &str) {
    call("grow", &[id.into()]);
    call("focus", &[id.into()]);
}

#[cfg(target_family = "wasm")]
mod here {
    use futures_channel::mpsc::{UnboundedReceiver, unbounded};
    use futures_util::StreamExt;
    use serde_json::Value;
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = purrlor)]
        fn listen(what: &str, about: &str, tell: &Closure<dyn FnMut(String)>) -> u32;
        #[wasm_bindgen(js_namespace = purrlor)]
        fn stop(number: u32);
        #[wasm_bindgen(thread_local_v2, js_name = purrlor)]
        static PAGE: js_sys::Object;
    }

    pub fn call(what: &str, about: &[Value]) {
        let function = PAGE.with(|page| js_sys::Reflect::get(page, &what.into())).ok().and_then(|found| found.dyn_into::<js_sys::Function>().ok());
        let about: js_sys::Array = about.iter().map(|value| js_sys::JSON::parse(&value.to_string()).unwrap_or(JsValue::NULL)).collect();
        if let Some(function) = function {
            let _ = function.apply(&JsValue::NULL, &about);
        }
    }

    pub struct Listening {
        number: u32,
        news: UnboundedReceiver<Value>,
        _tell: Closure<dyn FnMut(String)>,
    }

    impl Listening {
        pub fn new(what: &str, about: &str) -> Self {
            let (to, news) = unbounded();
            let tell = Closure::new(move |text: String| drop(to.unbounded_send(serde_json::from_str(&text).unwrap_or_default())));
            Self { number: listen(what, about, &tell), news, _tell: tell }
        }

        pub async fn next(&mut self) -> Option<Value> {
            self.news.next().await
        }
    }

    impl Drop for Listening {
        fn drop(&mut self) {
            stop(self.number);
        }
    }
}

#[cfg(not(target_family = "wasm"))]
mod here {
    use dioxus::document::{Eval, eval};
    use serde_json::{Value, json};

    pub fn call(what: &str, about: &[Value]) {
        eval(&format!("purrlor.{what}(...{})", json!(about)));
    }

    pub struct Listening(Eval);

    impl Listening {
        pub fn new(what: &str, about: &str) -> Self {
            Self(eval(&format!("const it = purrlor.listen({}, {}, (news) => dioxus.send(news)); await dioxus.recv(); purrlor.stop(it);", json!(what), json!(about))))
        }

        pub async fn next(&mut self) -> Option<Value> {
            self.0.recv::<String>().await.ok().map(|news| serde_json::from_str(&news).unwrap_or_default())
        }
    }

    impl Drop for Listening {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
}
