# ADR-0002 — Windows first, Android second

- Status: Accepted (answer to clarifying question 1)
- Date: 2026-12-01

## Decision
Windows 10 22H2+ / 11 x64 is the first shipping target. Android follows in Phase 10,
macOS/iOS in Phase 11.

## Implications
- Real-time protection: **filesystem minifilter** (altitude in the FSFilter Anti-Virus range
  320000–329999; production altitude must be requested from Microsoft).
- Firewall + VPN kill switch: **Windows Filtering Platform** (user-mode WFP filters from the
  service first; kernel callout only if per-flow inspection is required).
- VPN: **wireguard-nt** (kernel) with Wintun/boringtun userspace fallback.
- Ransomware rollback: VSS snapshots + our own copy-on-write backup for protected folders.
- Self-protection: Protected Process Light requires an **ELAM driver + Microsoft AV partner
  membership (MVI)** — an external prerequisite, tracked in the risk register (R-01, R-02).
- CI builds and tests the Rust core on `windows-latest` from Phase 0; the driver is built
  with the WDK in CI from Phase 2 (test-signed; EV/attestation signing is a release step).

## Limits of this cloud dev environment
Driver loading, WFP and VSS cannot be exercised in the Linux container. Those parts are
verified on the Windows CI runner and on a test VM (test-signing mode); the risk register
records this.
