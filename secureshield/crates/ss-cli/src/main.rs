//! `ssctl` — SecureShield service CLI.
//!
//! Phase 0 commands:
//! * `ssctl version`              — product and core-contract version
//! * `ssctl features [free|premium]` — plan-comparison table / gate check
//! * `ssctl pipeline`             — detection-layer evaluation order
//!
//! Scan, quarantine and update commands land in Phase 1.

use ss_core::entitlement::{tier_allows, Feature, Tier, FREE_VPN_MONTHLY_BYTES};
use ss_core::verdict::DetectionLayer;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("version") | None => {
            println!("{} {}", ss_core::PRODUCT_NAME, ss_core::VERSION);
            ExitCode::SUCCESS
        }
        Some("features") => features(args.get(1).map(String::as_str)),
        Some("pipeline") => {
            for (i, layer) in DetectionLayer::PIPELINE.iter().enumerate() {
                println!("{}. {layer}", i + 1);
            }
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("unknown command `{other}`\nusage: ssctl [version|features [free|premium]|pipeline]");
            ExitCode::from(2)
        }
    }
}

fn features(filter: Option<&str>) -> ExitCode {
    let only = match filter {
        None => None,
        Some("free") => Some(Tier::Free),
        Some("premium") => Some(Tier::Premium),
        Some(t) => {
            eprintln!("unknown tier `{t}` (expected free|premium)");
            return ExitCode::from(2);
        }
    };
    println!("{:<28} {:^6} {:^8}", "feature", "free", "premium");
    for f in Feature::ALL {
        let free = tier_allows(Tier::Free, f);
        // `free` lists what Free unlocks; `premium` lists what only Premium adds.
        if only.is_some_and(|t| (t == Tier::Free) != free) {
            continue;
        }
        let mark = |b: bool| if b { "yes" } else { "-" };
        println!("{:<28} {:^6} {:^8}", f.key(), mark(free), mark(true));
    }
    println!(
        "\nFree VPN allowance: {} MiB / month",
        FREE_VPN_MONTHLY_BYTES / (1024 * 1024)
    );
    ExitCode::SUCCESS
}
