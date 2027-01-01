//! Logic the services and the browser share: the same code decides on the server and answers in the app, compiled
//! there to WebAssembly (`wasm/logic`). The rules of this crate: pure functions only — no I/O, no clock, no time-zone
//! database, no dependencies — and no panics on any input, since the same code runs on a value typed by the owner a
//! moment ago.
#![forbid(unsafe_code)]

pub mod cost;
pub mod cron;
#[cfg(any(feature = "flow", test))]
pub mod flow;
#[cfg(feature = "i18n")]
pub mod i18n;
pub mod jobs;
pub mod secrets;
pub mod text;
