//! Password strength (zxcvbn) and the password generator.

use serde::Serialize;

/// Strength estimate.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Strength {
    /// 0 (very weak) … 4 (strong).
    pub score: u8,
    /// log10 of the estimated guesses.
    pub guesses_log10: f64,
    /// Offline crack time at 10 000 guesses/s (slow hash), human readable.
    pub crack_time: String,
    /// Main problem, if any.
    pub warning: Option<String>,
    /// Suggestions.
    pub suggestions: Vec<String>,
}

/// Estimate the strength of `pw`; `context` are words that make it weaker
/// (user name, site name).
#[must_use]
pub fn estimate(pw: &str, context: &[&str]) -> Strength {
    if pw.is_empty() {
        return Strength {
            score: 0,
            guesses_log10: 0.0,
            crack_time: "instant".into(),
            warning: Some("empty password".into()),
            suggestions: Vec::new(),
        };
    }
    // zxcvbn is quadratic in length; the tail adds nothing to the estimate.
    let head: String = pw.chars().take(100).collect();
    let e = zxcvbn::zxcvbn(&head, context);
    let fb = e.feedback();
    Strength {
        score: u8::from(e.score()),
        guesses_log10: e.guesses_log10(),
        crack_time: e
            .crack_times()
            .offline_slow_hashing_1e4_per_second()
            .to_string(),
        warning: fb
            .and_then(zxcvbn::feedback::Feedback::warning)
            .map(|w| w.to_string()),
        suggestions: fb
            .map(|f| f.suggestions().iter().map(ToString::to_string).collect())
            .unwrap_or_default(),
    }
}

/// Generator options.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenOptions {
    /// Length (8–128).
    pub length: usize,
    /// Include upper-case letters.
    pub upper: bool,
    /// Include digits.
    pub digits: bool,
    /// Include symbols.
    pub symbols: bool,
    /// Leave out look-alikes (`0O1lI`).
    pub no_ambiguous: bool,
}

impl Default for GenOptions {
    fn default() -> Self {
        Self {
            length: 20,
            upper: true,
            digits: true,
            symbols: true,
            no_ambiguous: true,
        }
    }
}

/// Uniform random index below `n` (rejection sampling, no modulo bias).
fn below(n: usize) -> usize {
    let n32 = u32::try_from(n).expect("small alphabet");
    let zone = u32::MAX - (u32::MAX % n32);
    loop {
        let v = u32::from_le_bytes(crate::crypto::random::<4>());
        if v < zone {
            return (v % n32) as usize;
        }
    }
}

/// Generate a random password containing at least one character of every
/// selected class.
#[must_use]
pub fn generate(o: GenOptions) -> String {
    let amb = |c: &char| !o.no_ambiguous || !"0O1lI|".contains(*c);
    let mut classes: Vec<Vec<char>> = vec![('a'..='z').filter(amb).collect()];
    if o.upper {
        classes.push(('A'..='Z').filter(amb).collect());
    }
    if o.digits {
        classes.push(('0'..='9').filter(amb).collect());
    }
    if o.symbols {
        classes.push("!#$%&*+-.:=?@^_~".chars().filter(amb).collect());
    }
    let len = o.length.clamp(8, 128);
    let all: Vec<char> = classes.concat();
    let mut out: Vec<char> = classes.iter().map(|c| c[below(c.len())]).collect();
    while out.len() < len {
        out.push(all[below(all.len())]);
    }
    // Fisher–Yates so the guaranteed characters are not at the front.
    for i in (1..out.len()).rev() {
        out.swap(i, below(i + 1));
    }
    out.into_iter().collect()
}

/// Random passphrase of `words` words from a built-in list (≈ 10.3 bits
/// per word), separated by `-`, with one digit appended.
#[must_use]
pub fn passphrase(words: usize) -> String {
    let n = words.clamp(4, 12);
    let mut v: Vec<String> = (0..n)
        .map(|_| WORDS[below(WORDS.len())].to_owned())
        .collect();
    v.push(below(10).to_string());
    v.join("-")
}

const WORDS: &[&str] = &[
    "acid", "acorn", "actor", "adapt", "agent", "alarm", "album", "alley", "amber", "anchor",
    "angle", "ankle", "apple", "apron", "arena", "armor", "arrow", "aspen", "atlas", "attic",
    "audio", "autumn", "avocado", "badge", "bagel", "baker", "bamboo", "banjo", "barrel", "basil",
    "beacon", "beaver", "bench", "berry", "bison", "blade", "blank", "blaze", "blend", "bloom",
    "board", "bonus", "boost", "bottle", "brave", "bread", "brick", "bridge", "brisk", "bronze",
    "brook", "brush", "bubble", "bucket", "buffalo", "bundle", "cabin", "cable", "cactus", "camel",
    "canal", "candle", "canoe", "canvas", "canyon", "carbon", "cargo", "carpet", "castle", "cedar",
    "cellar", "chalk", "charm", "cherry", "chess", "chief", "chimney", "cider", "cinema", "circle",
    "citrus", "clay", "cliff", "clock", "cloud", "clover", "coast", "cobalt", "cocoa", "comet",
    "copper", "coral", "cotton", "cougar", "crane", "crater", "crayon", "creek", "cricket",
    "crisp", "crown", "crystal", "cube", "curtain", "cycle", "dagger", "daisy", "delta", "denim",
    "desert", "diesel", "dingo", "dolphin", "domain", "donkey", "dragon", "drift", "drum", "dune",
    "eagle", "easel", "echo", "eclipse", "ember", "engine", "epoch", "equal", "falcon", "fable",
    "feather", "fern", "ferry", "fiber", "fiddle", "field", "flame", "flint", "flute", "focus",
    "forest", "fossil", "fox", "frost", "galaxy", "garden", "garlic", "gazelle", "gecko", "ginger",
    "glacier", "globe", "goblet", "gorilla", "granite", "grape", "gravel", "guitar", "gull",
    "hammer", "harbor", "harvest", "hazel", "helmet", "heron", "hollow", "honey", "horizon",
    "husky", "igloo", "island", "ivory", "jacket", "jaguar", "jasmine", "jelly", "jewel", "jungle",
    "kayak", "kernel", "kettle", "kiwi", "koala", "ladder", "lagoon", "lantern", "laser", "lava",
    "lemon", "lens", "lily", "linen", "lizard", "lobster", "locket", "lotus", "lunar", "magnet",
    "mango", "maple", "marble", "meadow", "melon", "mesa", "meteor", "mint", "mirror", "mosaic",
    "moss", "motor", "mural", "napkin", "nectar", "needle", "nickel", "noodle", "nutmeg", "oasis",
    "ocean", "olive", "onyx", "orbit", "orchid", "otter", "oyster", "paddle", "palace", "panda",
    "panther", "paper", "parrot", "pebble", "pelican", "pepper", "piano", "pigeon", "pillow",
    "pine", "pirate", "planet", "plaza", "plum", "polar", "pony", "poppy", "prism", "pulse",
    "puzzle", "quartz", "quill", "rabbit", "radar", "raven", "reef", "ribbon", "ridge", "river",
    "robin", "rocket", "saddle", "saffron", "salmon", "sandal", "satin", "scarf", "shadow",
    "shell", "shrimp", "signal", "silver", "sketch", "slate", "sleet", "smoke", "socket", "sonar",
    "spark", "sphinx", "spice", "spiral", "sponge", "spruce", "squid", "stable", "statue", "stone",
    "stream", "sugar", "summit", "sunset", "swan", "tablet", "tango", "temple", "thistle",
    "thunder", "tiger", "timber", "toast", "topaz", "torch", "tower", "tractor", "trumpet",
    "tulip", "tundra", "turtle", "umbrella", "valley", "velvet", "violet", "violin", "volcano",
    "wagon", "walnut", "walrus", "wave", "willow", "window", "winter", "wizard", "wolf", "yacht",
    "yarrow", "zebra", "zenith", "zephyr",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates() {
        assert_eq!(estimate("", &[]).score, 0);
        assert!(estimate("password", &[]).score <= 1);
        assert!(estimate("alice2024", &["alice"]).score <= 2);
        assert_eq!(estimate("q8$Lr!vW2#zKp9@tYm", &[]).score, 4);
        let long = "x".repeat(10_000);
        let _ = estimate(&long, &[]);
    }

    #[test]
    fn generator_covers_classes_and_is_random() {
        let o = GenOptions::default();
        let a = generate(o);
        assert_eq!(a.chars().count(), 20);
        assert!(a.chars().any(|c| c.is_ascii_lowercase()));
        assert!(a.chars().any(|c| c.is_ascii_uppercase()));
        assert!(a.chars().any(|c| c.is_ascii_digit()));
        assert!(a.chars().any(|c| !c.is_ascii_alphanumeric()));
        assert!(!a.chars().any(|c| "0O1lI|".contains(c)));
        assert_ne!(a, generate(o));
        let d = generate(GenOptions {
            length: 3,
            upper: false,
            digits: false,
            symbols: false,
            no_ambiguous: false,
        });
        assert_eq!(d.len(), 8);
        assert!(d.chars().all(|c| c.is_ascii_lowercase()));
        let p = passphrase(5);
        assert_eq!(p.split('-').count(), 6);
        assert!(estimate(&passphrase(6), &[]).score >= 3);
    }
}
