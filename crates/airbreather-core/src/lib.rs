//! Airbreather's AT Protocol core, kept free of UI code.

pub mod debug;
mod http;
mod identity;
pub mod model;
pub mod oauth;

pub use http::USER_AGENT;
