//! Threat verdicts and detection-layer ordering.
//!
//! The engine evaluates layers in [`DetectionLayer::PIPELINE`] order and stops
//! early once a layer returns a *conclusive* verdict (see
//! [`Verdict::is_conclusive`]). When several layers report, [`Verdict::combine`]
//! picks the most severe result; ties keep the earlier (cheaper, more certain)
//! layer so the explanation shown to the user is the most precise one.

use core::fmt;

/// Severity of a finding, ordered from harmless to critical.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThreatLevel {
    /// Known good (signed by a trusted publisher, or allow-listed).
    Clean,
    /// Nothing found, but not positively known good either.
    Unknown,
    /// Potentially unwanted program (adware, bundler, crypto-miner).
    Pup,
    /// Suspicious traits; quarantine is recommended but asks the user.
    Suspicious,
    /// Confirmed malware; quarantined automatically.
    Malicious,
}

impl ThreatLevel {
    /// Whether this level triggers automatic quarantine without asking.
    pub const fn auto_quarantine(self) -> bool {
        matches!(self, Self::Malicious)
    }

    /// Stable machine key (database, JSON, logs).
    pub const fn key(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Unknown => "unknown",
            Self::Pup => "pup",
            Self::Suspicious => "suspicious",
            Self::Malicious => "malicious",
        }
    }

    /// Parse a [`ThreatLevel::key`].
    pub fn from_key(s: &str) -> Option<Self> {
        [
            Self::Clean,
            Self::Unknown,
            Self::Pup,
            Self::Suspicious,
            Self::Malicious,
        ]
        .into_iter()
        .find(|l| l.key() == s)
    }

    /// Plain-language label for threat cards (English; i18n keys come in Phase 3).
    pub const fn label(self) -> &'static str {
        match self {
            Self::Clean => "Safe",
            Self::Unknown => "Not yet rated",
            Self::Pup => "Potentially unwanted",
            Self::Suspicious => "Suspicious",
            Self::Malicious => "Dangerous",
        }
    }
}

/// The detection layer that produced a verdict, in evaluation order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DetectionLayer {
    /// User / policy allow-list or block-list (hash, path, publisher).
    Exclusion,
    /// Local verdict cache keyed by SHA-256 + file identity.
    Cache,
    /// Signed signature database (YARA-X rules + hash sets).
    Signature,
    /// Generic heuristic rules (PE anomalies, packers, macros).
    Heuristic,
    /// Static ML model over extracted features.
    StaticMl,
    /// Cloud hash reputation (bloom-filter pre-check, then API).
    CloudReputation,
    /// Runtime behaviour rules (process telemetry).
    Behavior,
}

impl DetectionLayer {
    /// Order in which the on-access / on-demand pipeline evaluates layers.
    pub const PIPELINE: [Self; 7] = [
        Self::Exclusion,
        Self::Cache,
        Self::Signature,
        Self::Heuristic,
        Self::StaticMl,
        Self::CloudReputation,
        Self::Behavior,
    ];
}

impl DetectionLayer {
    /// Parse the [`fmt::Display`] form.
    pub fn from_key(s: &str) -> Option<Self> {
        Self::PIPELINE.into_iter().find(|l| l.to_string() == s)
    }
}

impl fmt::Display for DetectionLayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Exclusion => "exclusion",
            Self::Cache => "cache",
            Self::Signature => "signature",
            Self::Heuristic => "heuristic",
            Self::StaticMl => "static-ml",
            Self::CloudReputation => "cloud-reputation",
            Self::Behavior => "behavior",
        };
        f.write_str(s)
    }
}

/// The result of one layer (or the combined result of the pipeline).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// Severity.
    pub level: ThreatLevel,
    /// Layer that produced it.
    pub layer: DetectionLayer,
    /// Detection name, e.g. `EICAR-Test-File` or `Heur.PE.PackedHighEntropy`.
    pub name: Option<String>,
    /// Confidence in `0..=100`. Signature and exclusion hits are 100.
    pub confidence: u8,
}

impl Verdict {
    /// A verdict with no finding from `layer`.
    pub fn unknown(layer: DetectionLayer) -> Self {
        Self {
            level: ThreatLevel::Unknown,
            layer,
            name: None,
            confidence: 0,
        }
    }

    /// Construct a verdict; confidence is clamped to 100.
    pub fn new(
        level: ThreatLevel,
        layer: DetectionLayer,
        name: Option<&str>,
        confidence: u8,
    ) -> Self {
        Self {
            level,
            layer,
            name: name.map(str::to_owned),
            confidence: confidence.min(100),
        }
    }

    /// A conclusive verdict ends the pipeline early: an exclusion or cache hit
    /// of any level, or a `Malicious` result with confidence >= 90.
    pub fn is_conclusive(&self) -> bool {
        match self.layer {
            DetectionLayer::Exclusion | DetectionLayer::Cache => self.level != ThreatLevel::Unknown,
            _ => self.level == ThreatLevel::Malicious && self.confidence >= 90,
        }
    }

    /// Combine two verdicts: an exclusion that says `Clean` always wins (the
    /// user allow-listed it); otherwise the higher level wins, then the higher
    /// confidence, then the earlier layer.
    #[must_use]
    pub fn combine(self, other: Self) -> Self {
        let is_allow =
            |v: &Self| v.layer == DetectionLayer::Exclusion && v.level == ThreatLevel::Clean;
        if is_allow(&self) {
            return self;
        }
        if is_allow(&other) {
            return other;
        }
        let key = |v: &Self| (v.level, v.confidence, core::cmp::Reverse(v.layer));
        if key(&other) > key(&self) {
            other
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DetectionLayer as L;
    use ThreatLevel as T;

    #[test]
    fn levels_are_ordered_by_severity() {
        assert!(T::Clean < T::Unknown && T::Unknown < T::Pup);
        assert!(T::Pup < T::Suspicious && T::Suspicious < T::Malicious);
        assert!(T::Malicious.auto_quarantine());
        assert!(!T::Suspicious.auto_quarantine());
    }

    #[test]
    fn pipeline_order_matches_enum_order() {
        let mut sorted = L::PIPELINE;
        sorted.sort();
        assert_eq!(sorted, L::PIPELINE);
    }

    #[test]
    fn more_severe_verdict_wins() {
        let a = Verdict::new(T::Suspicious, L::Heuristic, Some("Heur.A"), 70);
        let b = Verdict::new(T::Malicious, L::StaticMl, Some("ML.B"), 60);
        assert_eq!(a.clone().combine(b.clone()).name.as_deref(), Some("ML.B"));
        assert_eq!(b.combine(a).name.as_deref(), Some("ML.B"));
    }

    #[test]
    fn tie_prefers_earlier_layer() {
        let sig = Verdict::new(T::Malicious, L::Signature, Some("Sig"), 100);
        let cloud = Verdict::new(T::Malicious, L::CloudReputation, Some("Cloud"), 100);
        assert_eq!(cloud.combine(sig).layer, L::Signature);
    }

    #[test]
    fn allow_list_overrides_detection() {
        let allow = Verdict::new(T::Clean, L::Exclusion, None, 100);
        let bad = Verdict::new(T::Malicious, L::Signature, Some("Sig"), 100);
        assert_eq!(bad.clone().combine(allow.clone()).level, T::Clean);
        assert_eq!(allow.combine(bad).level, T::Clean);
    }

    #[test]
    fn conclusiveness() {
        assert!(Verdict::new(T::Malicious, L::Signature, None, 100).is_conclusive());
        assert!(!Verdict::new(T::Malicious, L::StaticMl, None, 80).is_conclusive());
        assert!(Verdict::new(T::Clean, L::Cache, None, 100).is_conclusive());
        assert!(!Verdict::unknown(L::Cache).is_conclusive());
    }

    #[test]
    fn keys_roundtrip() {
        for l in [T::Clean, T::Unknown, T::Pup, T::Suspicious, T::Malicious] {
            assert_eq!(T::from_key(l.key()), Some(l));
        }
        for l in L::PIPELINE {
            assert_eq!(L::from_key(&l.to_string()), Some(l));
        }
        assert_eq!(T::from_key("nope"), None);
    }

    #[test]
    fn confidence_is_clamped() {
        assert_eq!(
            Verdict::new(T::Pup, L::Heuristic, None, 250).confidence,
            100
        );
    }
}
