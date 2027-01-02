//! Purrlor in a terminal: Spaces, channels and direct messages on the core that every other app uses. `App` is what
//! is on the screen and what a key does, `draw` puts it there, and `session` is who is signed in.
pub mod app;
mod cats;
pub mod draw;
mod lines;
pub mod session;
mod typing;
mod words;
