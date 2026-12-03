//! SecureShield VPN core (ADR-0012).
//!
//! * [`tunnel`] — WireGuard client data plane (boringtun) over a packet device.
//! * [`gateway`] — userspace demo gateway (responder or NAT egress).
//! * [`cidr`] — split-tunnel route computation.
//! * [`directory`] — gateways (three public demo gateways in Phase 5).
//! * [`keys`] — keys and deterministic tunnel addresses.
//! * [`leaktest`] — exit-address and DNS leak tests through the OS stack.
//! * [`session`] — a connection through the OS (adapter, routes, DNS).
//! * [`settings`] — stored VPN settings and monthly usage.
//! * [`os`] — routes, DNS and kill switch per operating system.
//! * [`packet`] — minimal IPv4/UDP/ICMP/DNS codec for the gateway services.

pub mod cidr;
pub mod directory;
pub mod gateway;
pub mod keys;
pub mod leaktest;
pub mod os;
pub mod packet;
pub mod session;
pub mod settings;
pub mod tunnel;

#[cfg(test)]
mod tests;
