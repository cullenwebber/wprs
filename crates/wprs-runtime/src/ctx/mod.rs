//! The crate context traits `Ctx` implements, one file per crate.
//!
//! A new method on a crate's context trait goes in that crate's file here,
//! not in main.rs. A trait from a crate without a file gets a new file and
//! one `mod` line below.

mod admin;
pub(crate) mod auth;
mod feeds;
mod formatting;
mod hooks;
mod http_client;
mod mail;
mod model;
mod options;
mod post_api;
mod query;
pub(crate) mod sdk;
mod theme;
