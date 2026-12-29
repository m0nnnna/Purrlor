//! What a browser does its own way: the connection, the clock and waiting.
#[cfg(not(target_family = "wasm"))]
mod here {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use futures_util::{SinkExt, StreamExt, stream::{SplitSink, SplitStream}};
    use purrlor_protocol::MAX_FRAME;
    use tokio::net::TcpStream;
    use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config, tungstenite::{Message, protocol::WebSocketConfig}};

    type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
    pub struct Out(SplitSink<Socket, Message>);
    pub struct In(SplitStream<Socket>);

    /// Milliseconds since 1970, by this device's clock.
    pub fn now() -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as i64)
    }

    pub async fn sleep(time: Duration) {
        tokio::time::sleep(time).await;
    }

    pub fn spawn(work: impl Future<Output = ()> + Send + 'static) {
        tokio::spawn(work);
    }

    pub async fn connect(address: &str) -> Option<(Out, In)> {
        // Which encryption code to use, unless another part of the app has chosen. Without one, connecting panics.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let limits = WebSocketConfig::default().max_message_size(Some(MAX_FRAME)).max_frame_size(Some(MAX_FRAME));
        let (socket, _) = connect_async_with_config(address, Some(limits), true).await.ok()?;
        let (to, from) = socket.split();
        Some((Out(to), In(from)))
    }

    impl Out {
        /// False once the connection is gone.
        pub async fn send(&mut self, frame: Vec<u8>) -> bool {
            self.0.send(Message::binary(frame)).await.is_ok()
        }
    }

    impl In {
        /// The next frame, or nothing in it for a sign of life. `None` once the connection is gone.
        pub async fn next(&mut self) -> Option<Vec<u8>> {
            match self.0.next().await? {
                Ok(Message::Binary(bytes)) => Some(bytes.into()),
                Ok(Message::Close(_)) | Err(_) => None,
                Ok(_) => Some(Vec::new()),
            }
        }
    }
}

#[cfg(target_family = "wasm")]
mod here {
    use std::time::Duration;

    use futures_util::{SinkExt, StreamExt, stream::{SplitSink, SplitStream}};
    use gloo_net::websocket::{Message, futures::WebSocket};

    pub struct Out(SplitSink<WebSocket, Message>);
    pub struct In(SplitStream<WebSocket>);

    pub fn now() -> i64 {
        js_sys::Date::now() as i64
    }

    pub async fn sleep(time: Duration) {
        // The browser counts in 32 bits, and takes anything longer for 0.
        gloo_timers::future::TimeoutFuture::new(time.as_millis().min(i32::MAX as u128) as u32).await;
    }

    pub fn spawn(work: impl Future<Output = ()> + 'static) {
        wasm_bindgen_futures::spawn_local(work);
    }

    pub async fn connect(address: &str) -> Option<(Out, In)> {
        let (to, from) = WebSocket::open(address).ok()?.split();
        Some((Out(to), In(from)))
    }

    impl Out {
        /// Also waits until the connection is there. False once it is gone.
        pub async fn send(&mut self, frame: Vec<u8>) -> bool {
            self.0.send(Message::Bytes(frame)).await.is_ok()
        }
    }

    impl In {
        pub async fn next(&mut self) -> Option<Vec<u8>> {
            match self.0.next().await? {
                Ok(Message::Bytes(bytes)) => Some(bytes),
                Ok(Message::Text(_)) => Some(Vec::new()),
                Err(_) => None,
            }
        }
    }
}

use std::{pin::pin, time::Duration};

use futures_util::future::{Either, select};

pub use here::*;

/// `None` if it takes too long.
pub async fn within<T>(time: Duration, work: impl Future<Output = T>) -> Option<T> {
    match select(pin!(work), pin!(sleep(time))).await {
        Either::Left((done, _)) => Some(done),
        Either::Right(_) => None,
    }
}
