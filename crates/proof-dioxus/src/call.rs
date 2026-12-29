//! `PROOF_CALL=1`: a call's video, received in Rust and drawn in the web view. The page fetches each
//! new picture from the app over Dioxus's own address, and draws it on a canvas.
use std::sync::{Arc, Mutex};

use dioxus::{
    desktop::{use_asset_handler, wry::http::Response},
    prelude::*,
};
use proof_voice::Frame;

const DRAW: &str = r#"
const canvas = document.querySelector('canvas');
const drawing = canvas.getContext('2d');
let drawn = 0;
let last = '';
const costs = [];
const end = performance.now() + 9000;
while (performance.now() < end) {
  const from = performance.now();
  const answer = await fetch('/frame/' + from, { cache: 'no-store' });
  const [id, width, height] = (answer.headers.get('x-frame') ?? '').split(' ');
  if (!id || id === last) { await new Promise((done) => requestAnimationFrame(done)); continue; }
  const pixels = new Uint8ClampedArray(await answer.arrayBuffer());
  last = id;
  canvas.width = Number(width);
  canvas.height = Number(height);
  drawing.putImageData(new ImageData(pixels, canvas.width), 0, 0);
  drawn += 1;
  costs.push(performance.now() - from);
}
costs.sort((a, b) => a - b);
return { drawn, perPictureMs: costs[costs.length >> 1], webrtc: typeof RTCPeerConnection !== 'undefined' };
"#;

#[component]
pub fn Call() -> Element {
    let latest = use_hook(|| Arc::new(Mutex::new((0usize, None::<Frame>))));
    let shown = latest.clone();
    use_asset_handler("frame", move |_, responder| {
        let latest = shown.lock().unwrap();
        let mut answer = Response::builder().header("access-control-expose-headers", "x-frame");
        let mut body = Vec::new();
        if let (id, Some(frame)) = &*latest {
            answer = answer.header("x-frame", format!("{id} {} {}", frame.width, frame.height));
            body = frame.rgba.clone();
        }
        responder.respond(answer.body(body).expect("an answer"));
    });
    use_future(move || {
        let latest = latest.clone();
        async move {
            let call = tokio::spawn(proof_voice::call(10, move |frame| {
                let mut latest = latest.lock().unwrap();
                latest.0 += 1;
                latest.1 = Some(frame);
            }));
            let drawn = document::eval(DRAW).await;
            println!("{{\"call\":{},\"page\":{}}}", call.await.unwrap_or_default(), drawn.map_or_else(|e| format!("\"{e:?}\""), |v| v.to_string()));
            std::process::exit(0);
        }
    });
    rsx! { canvas { style: "width:100%;background:#000" } }
}
