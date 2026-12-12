//! SecureShield web and e-mail shield.
//!
//! - [`target`]: URL / host normalisation and registrable domains.
//! - [`reputation`]: signed domain and URL lists.
//! - [`heuristics`]: phishing heuristics (look-alikes, typos, URL tricks).
//! - [`policy`]: user settings and the verdict ([`policy::Shield`]).
//! - [`dns`]: local DNS filter (blocking for every application).
//! - [`mail`]: e-mail analysis (attachments, links, sender spoofing).

pub mod dns;
pub mod dnscache;
pub mod heuristics;
pub mod mail;
pub mod policy;
pub mod reputation;
pub mod target;

pub use policy::{Action, Shield, Source, Verdict, WebSettings};
pub use ss_sigdb::{WebCategory, WebLists};
