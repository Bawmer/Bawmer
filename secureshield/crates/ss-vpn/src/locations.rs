//! Catalogue of VPN locations.
//!
//! A location is where a gateway exits to the internet. The catalogue gives
//! every location a stable id, its country and region, and two flags used
//! by China mode:
//!
//! * `china_route` — a good exit for users **inside** mainland China (short,
//!   well-peered paths: Hong Kong, Taiwan, Japan, Korea, Singapore, US West).
//!   China mode tries these first, in this order.
//! * `mainland_cn` — the exit itself is in mainland China (an IP address in
//!   China, e.g. for Chinese streaming and banking services from abroad).
//!   Operating a VPN server in mainland China requires a licence from the
//!   Ministry of Industry and Information Technology (MIIT) and a licensed
//!   local hosting partner; see `docs/vpn-locations.md`.
//!
//! The catalogue is metadata only. Which locations are actually available
//! is decided by the gateways in the signed directory.

use serde::Serialize;

/// One location.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Location {
    /// Stable id, also the default gateway id prefix (`jp-tyo`).
    pub id: &'static str,
    /// ISO 3166-1 alpha-2 country code.
    pub country: &'static str,
    /// Country name (English).
    pub country_name: &'static str,
    /// City.
    pub city: &'static str,
    /// Region for grouping in the UI.
    pub region: Region,
    /// Requires Premium.
    pub premium: bool,
    /// Rank as an exit for users inside mainland China (lower is better;
    /// `0` = not a China route).
    pub china_route: u8,
    /// The exit is in mainland China.
    pub mainland_cn: bool,
}

/// UI region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Region {
    /// Europe.
    Europe,
    /// North America.
    NorthAmerica,
    /// South America.
    SouthAmerica,
    /// Asia and Pacific.
    AsiaPacific,
    /// Middle East and Africa.
    MiddleEastAfrica,
}

const fn loc(
    id: &'static str,
    country: &'static str,
    country_name: &'static str,
    city: &'static str,
    region: Region,
    premium: bool,
    china_route: u8,
) -> Location {
    Location {
        id,
        country,
        country_name,
        city,
        region,
        premium,
        china_route,
        mainland_cn: false,
    }
}

use Region::{
    AsiaPacific as Ap, Europe as Eu, MiddleEastAfrica as Mea, NorthAmerica as Na,
    SouthAmerica as Sa,
};

/// All locations.
pub const LOCATIONS: &[Location] = &[
    // Europe
    loc("de-fra", "DE", "Germany", "Frankfurt", Eu, false, 0),
    loc("nl-ams", "NL", "Netherlands", "Amsterdam", Eu, true, 0),
    loc("gb-lon", "GB", "United Kingdom", "London", Eu, true, 0),
    loc("fr-par", "FR", "France", "Paris", Eu, true, 0),
    loc("ch-zrh", "CH", "Switzerland", "Zurich", Eu, true, 0),
    loc("se-sto", "SE", "Sweden", "Stockholm", Eu, true, 0),
    loc("es-mad", "ES", "Spain", "Madrid", Eu, true, 0),
    loc("it-mil", "IT", "Italy", "Milan", Eu, true, 0),
    loc("pl-waw", "PL", "Poland", "Warsaw", Eu, true, 0),
    loc("at-vie", "AT", "Austria", "Vienna", Eu, true, 0),
    loc("ie-dub", "IE", "Ireland", "Dublin", Eu, true, 0),
    loc("no-osl", "NO", "Norway", "Oslo", Eu, true, 0),
    loc("fi-hel", "FI", "Finland", "Helsinki", Eu, true, 0),
    loc("ro-buh", "RO", "Romania", "Bucharest", Eu, true, 0),
    // North America
    loc("us-nyc", "US", "United States", "New York", Na, true, 0),
    loc("us-lax", "US", "United States", "Los Angeles", Na, true, 6),
    loc("us-sjc", "US", "United States", "San Jose", Na, true, 7),
    loc("us-mia", "US", "United States", "Miami", Na, true, 0),
    loc("us-chi", "US", "United States", "Chicago", Na, true, 0),
    loc("ca-tor", "CA", "Canada", "Toronto", Na, true, 0),
    loc("ca-van", "CA", "Canada", "Vancouver", Na, true, 8),
    loc("mx-mex", "MX", "Mexico", "Mexico City", Na, true, 0),
    // South America
    loc("br-sao", "BR", "Brazil", "São Paulo", Sa, true, 0),
    loc("ar-bue", "AR", "Argentina", "Buenos Aires", Sa, true, 0),
    loc("cl-scl", "CL", "Chile", "Santiago", Sa, true, 0),
    // Asia-Pacific
    loc("hk-hkg", "HK", "Hong Kong", "Hong Kong", Ap, true, 1),
    loc("tw-tpe", "TW", "Taiwan", "Taipei", Ap, true, 2),
    loc("jp-tyo", "JP", "Japan", "Tokyo", Ap, true, 3),
    loc("kr-sel", "KR", "South Korea", "Seoul", Ap, true, 4),
    loc("sg-sin", "SG", "Singapore", "Singapore", Ap, true, 5),
    loc("jp-osa", "JP", "Japan", "Osaka", Ap, true, 9),
    loc("mo-mfm", "MO", "Macau", "Macau", Ap, true, 10),
    loc("au-syd", "AU", "Australia", "Sydney", Ap, true, 0),
    loc("nz-akl", "NZ", "New Zealand", "Auckland", Ap, true, 0),
    loc("in-bom", "IN", "India", "Mumbai", Ap, true, 0),
    loc("th-bkk", "TH", "Thailand", "Bangkok", Ap, true, 0),
    loc("my-kul", "MY", "Malaysia", "Kuala Lumpur", Ap, true, 0),
    loc("vn-sgn", "VN", "Vietnam", "Ho Chi Minh City", Ap, true, 0),
    loc("ph-mnl", "PH", "Philippines", "Manila", Ap, true, 0),
    loc("id-jkt", "ID", "Indonesia", "Jakarta", Ap, true, 0),
    // Mainland China exits (licensed partner required; see module docs).
    Location {
        id: "cn-sha",
        country: "CN",
        country_name: "China",
        city: "Shanghai",
        region: Ap,
        premium: true,
        china_route: 0,
        mainland_cn: true,
    },
    Location {
        id: "cn-bjs",
        country: "CN",
        country_name: "China",
        city: "Beijing",
        region: Ap,
        premium: true,
        china_route: 0,
        mainland_cn: true,
    },
    Location {
        id: "cn-szx",
        country: "CN",
        country_name: "China",
        city: "Shenzhen",
        region: Ap,
        premium: true,
        china_route: 0,
        mainland_cn: true,
    },
    // Middle East and Africa
    loc(
        "ae-dxb",
        "AE",
        "United Arab Emirates",
        "Dubai",
        Mea,
        true,
        0,
    ),
    loc("il-tlv", "IL", "Israel", "Tel Aviv", Mea, true, 0),
    loc("tr-ist", "TR", "Turkey", "Istanbul", Mea, true, 0),
    loc("za-jnb", "ZA", "South Africa", "Johannesburg", Mea, true, 0),
    loc("eg-cai", "EG", "Egypt", "Cairo", Mea, true, 0),
    loc("ng-los", "NG", "Nigeria", "Lagos", Mea, true, 0),
];

/// Look up a location by id.
pub fn by_id(id: &str) -> Option<&'static Location> {
    LOCATIONS.iter().find(|l| l.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_is_consistent() {
        let mut ids: Vec<_> = LOCATIONS.iter().map(|l| l.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), LOCATIONS.len(), "unique ids");
        assert!(LOCATIONS.len() >= 45);
        for l in LOCATIONS {
            assert_eq!(l.country.len(), 2);
            assert!(
                l.id.starts_with(&l.country.to_ascii_lowercase()),
                "{}",
                l.id
            );
            assert!(
                !(l.mainland_cn && l.china_route > 0),
                "a CN exit is no route into CN"
            );
        }
        let mut ranks: Vec<_> = LOCATIONS
            .iter()
            .filter(|l| l.china_route > 0)
            .map(|l| l.china_route)
            .collect();
        ranks.sort_unstable();
        assert_eq!(
            ranks,
            (1..=10).collect::<Vec<_>>(),
            "China route ranks are 1..=10"
        );
        assert_eq!(by_id("hk-hkg").map(|l| l.china_route), Some(1));
        assert!(by_id("cn-sha").is_some_and(|l| l.mainland_cn));
        assert_eq!(
            LOCATIONS.iter().filter(|l| !l.premium).count(),
            1,
            "one free location"
        );
    }
}
