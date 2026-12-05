//! The web page an outsider sees. A small HTTP/1.1 server with hard limits: no listing, no
//! scripts, and nothing reachable without a note's share token.
//!
//! It speaks plain HTTP. On the open internet put it behind HTTPS (Tailscale Funnel, Caddy, …).

pub mod client;
mod page;
mod server;

pub use server::{Server, handle, start};

#[derive(Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    /// Extra headers.
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}
