//! Dual-mode Dictionary & Thesaurus plugin: instant offline inline definitions/synonyms
//! plus dedicated search view with optional system dictionary and HTTPS Free Dictionary API.
use super::*;
use cast_platform::OsProfile;
use cast_plugin_api::{PreferenceKind, PreferenceSpec};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

const ID: &str = "builtin.dictionary";
const TITLE: &str = "Dictionary & Thesaurus";
const PLACEHOLDER: &str = "Look up a word for definitions, synonyms and antonyms…";
const MAX_HTTP_BYTES: usize = 256 * 1024;
const MAX_CACHE_ENTRIES: usize = 256;
const SYSTEM_BIN_DIRS: &[&str] = &["/usr/bin", "/usr/local/bin", "/run/current-system/sw/bin"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Definition {
    pub text: String,
    pub example: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Meaning {
    pub part_of_speech: String,
    pub definitions: Vec<Definition>,
    pub synonyms: Vec<String>,
    pub antonyms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub word: String,
    pub phonetic: Option<String>,
    pub meanings: Vec<Meaning>,
    pub source: String,
}

impl Entry {
    fn primary_definition(&self) -> Option<(&str, &str)> {
        for meaning in &self.meanings {
            if let Some(def) = meaning.definitions.first() {
                return Some((meaning.part_of_speech.as_str(), def.text.as_str()));
            }
        }
        None
    }

    fn all_synonyms(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for meaning in &self.meanings {
            for syn in &meaning.synonyms {
                if seen.insert(syn.to_ascii_lowercase()) {
                    out.push(syn.clone());
                }
            }
        }
        out
    }

    fn all_antonyms(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for meaning in &self.meanings {
            for ant in &meaning.antonyms {
                if seen.insert(ant.to_ascii_lowercase()) {
                    out.push(ant.clone());
                }
            }
        }
        out
    }

    pub(crate) fn detail_markdown(&self) -> String {
        let mut md = format!("# {}\n", self.word);
        if let Some(phonetic) = &self.phonetic {
            md.push_str(&format!("\n*{phonetic}*\n"));
        }
        for meaning in &self.meanings {
            md.push_str(&format!("\n## *{}*\n", meaning.part_of_speech));
            for (idx, def) in meaning.definitions.iter().enumerate() {
                md.push_str(&format!("{}. {}\n", idx + 1, def.text));
                if let Some(example) = &def.example {
                    md.push_str(&format!("   > *\"{example}\"*\n"));
                }
            }
        }
        let synonyms = self.all_synonyms();
        if !synonyms.is_empty() {
            md.push_str(&format!("\n### Synonyms\n{}\n", synonyms.join(", ")));
        }
        let antonyms = self.all_antonyms();
        if !antonyms.is_empty() {
            md.push_str(&format!("\n### Antonyms\n{}\n", antonyms.join(", ")));
        }
        md
    }
}

struct OfflineEntry {
    word: &'static str,
    phonetic: &'static str,
    pos: &'static str,
    definition: &'static str,
    example: &'static str,
    synonyms: &'static [&'static str],
    antonyms: &'static [&'static str],
}

impl OfflineEntry {
    fn to_entry(&self) -> Entry {
        Entry {
            word: self.word.into(),
            phonetic: (!self.phonetic.is_empty()).then(|| self.phonetic.into()),
            meanings: vec![Meaning {
                part_of_speech: self.pos.into(),
                definitions: vec![Definition {
                    text: self.definition.into(),
                    example: (!self.example.is_empty()).then(|| self.example.into()),
                }],
                synonyms: self.synonyms.iter().map(|s| (*s).into()).collect(),
                antonyms: self.antonyms.iter().map(|s| (*s).into()).collect(),
            }],
            source: "Offline Lexicon".into(),
        }
    }
}

const OFFLINE_LEXICON: &[OfflineEntry] = &[
    OfflineEntry {
        word: "abstract",
        phonetic: "/ˈæbstrækt/",
        pos: "adjective",
        definition: "Existing in thought or as an idea without a concrete physical form.",
        example: "Software layers separate abstract interfaces from hardware details.",
        synonyms: &["theoretical", "conceptual", "intangible", "general"],
        antonyms: &["concrete", "tangible", "specific"],
    },
    OfflineEntry {
        word: "agile",
        phonetic: "/ˈædʒaɪl/",
        pos: "adjective",
        definition: "Able to move or adapt quickly, lightly, and effectively.",
        example: "An agile team responds smoothly to changing user feedback.",
        synonyms: &["nimble", "quick", "flexible", "adaptable"],
        antonyms: &["rigid", "stiff", "sluggish"],
    },
    OfflineEntry {
        word: "algorithm",
        phonetic: "/ˈælɡərɪðəm/",
        pos: "noun",
        definition: "A finite, step-by-step procedure for solving a problem or performing a computation.",
        example: "Binary search is an efficient lookup algorithm on sorted arrays.",
        synonyms: &["procedure", "method", "formula", "routine"],
        antonyms: &["guesswork", "improvisation"],
    },
    OfflineEntry {
        word: "ambiguous",
        phonetic: "/æmˈbɪɡjuəs/",
        pos: "adjective",
        definition: "Open to more than one interpretation; lacking a single clear meaning.",
        example: "Avoid ambiguous error messages when validating user input.",
        synonyms: &["vague", "unclear", "equivocal", "cryptic"],
        antonyms: &["clear", "explicit", "unambiguous", "definite"],
    },
    OfflineEntry {
        word: "analogous",
        phonetic: "/əˈnæləɡəs/",
        pos: "adjective",
        definition: "Comparable in certain respects, typically in a way that clarifies a concept.",
        example: "A channel in Rust is analogous to a thread-safe queue.",
        synonyms: &["comparable", "similar", "parallel", "akin"],
        antonyms: &["dissimilar", "unrelated", "different"],
    },
    OfflineEntry {
        word: "antonym",
        phonetic: "/ˈæntənɪm/",
        pos: "noun",
        definition: "A word opposite in meaning to another word.",
        example: "Slow is a common antonym of fast.",
        synonyms: &["opposite", "contrary", "converse"],
        antonyms: &["synonym", "equivalent"],
    },
    OfflineEntry {
        word: "asynchronous",
        phonetic: "/eɪˈsɪŋkrənəs/",
        pos: "adjective",
        definition: "Not occurring at the same time; allowing work to proceed without blocking the caller.",
        example: "Asynchronous I/O keeps the interface responsive during network requests.",
        synonyms: &["non-blocking", "deferred", "concurrent"],
        antonyms: &["synchronous", "blocking", "sequential"],
    },
    OfflineEntry {
        word: "atomic",
        phonetic: "/əˈtɒmɪk/",
        pos: "adjective",
        definition: "Indivisible; an operation that completes wholly without observable intermediate states.",
        example: "Renaming a file within the same directory is an atomic operation.",
        synonyms: &["indivisible", "unitary", "all-or-nothing"],
        antonyms: &["divisible", "composite", "partial"],
    },
    OfflineEntry {
        word: "benchmark",
        phonetic: "/ˈbɛntʃmɑːrk/",
        pos: "noun",
        definition: "A standard or measurement used to evaluate and compare performance.",
        example: "The latency benchmark confirmed sub-millisecond search times.",
        synonyms: &["standard", "baseline", "yardstick", "metric"],
        antonyms: &["estimate", "guess"],
    },
    OfflineEntry {
        word: "brevity",
        phonetic: "/ˈbrɛvəti/",
        pos: "noun",
        definition: "Concise and exact use of words in writing or speech.",
        example: "Command-line help text benefits greatly from brevity.",
        synonyms: &["conciseness", "shortness", "terseness", "economy"],
        antonyms: &["verbosity", "lengthiness", "wordiness"],
    },
    OfflineEntry {
        word: "cache",
        phonetic: "/kæʃ/",
        pos: "noun",
        definition: "A fast temporary store holding frequently accessed data to speed up future requests.",
        example: "Clearing the cache forces a fresh read from disk.",
        synonyms: &["store", "buffer", "stash", "reserve"],
        antonyms: &[],
    },
    OfflineEntry {
        word: "candid",
        phonetic: "/ˈkændɪd/",
        pos: "adjective",
        definition: "Truthful, straightforward, and frank in expression.",
        example: "She gave candid feedback during the design review.",
        synonyms: &["frank", "honest", "direct", "forthright"],
        antonyms: &["evasive", "guarded", "deceptive"],
    },
    OfflineEntry {
        word: "catalyst",
        phonetic: "/ˈkætəlɪst/",
        pos: "noun",
        definition: "A person or event that accelerates significant change or action.",
        example: "The outage served as a catalyst for automated recovery tests.",
        synonyms: &["spark", "impetus", "stimulus", "trigger"],
        antonyms: &["deterrent", "obstacle", "inhibitor"],
    },
    OfflineEntry {
        word: "clarity",
        phonetic: "/ˈklærəti/",
        pos: "noun",
        definition: "The quality of being coherent, lucid, and easy to understand.",
        example: "Prioritize clarity over cleverness when writing shared code.",
        synonyms: &["lucidity", "clearness", "precision", "transparency"],
        antonyms: &["obscurity", "confusion", "ambiguity"],
    },
    OfflineEntry {
        word: "coherent",
        phonetic: "/koʊˈhɪərənt/",
        pos: "adjective",
        definition: "Logical, consistent, and forming a unified whole.",
        example: "The modules follow a coherent naming convention.",
        synonyms: &["logical", "consistent", "unified", "orderly"],
        antonyms: &["incoherent", "fragmented", "disjointed"],
    },
    OfflineEntry {
        word: "concise",
        phonetic: "/kənˈsaɪs/",
        pos: "adjective",
        definition: "Giving a lot of information clearly and in a few words.",
        example: "Keep commit summaries concise and descriptive.",
        synonyms: &["brief", "succinct", "terse", "compact"],
        antonyms: &["verbose", "wordy", "rambling"],
    },
    OfflineEntry {
        word: "concurrent",
        phonetic: "/kənˈkʌrənt/",
        pos: "adjective",
        definition: "Existing, happening, or making progress at the same time.",
        example: "Concurrent workers process independent queries in parallel.",
        synonyms: &["simultaneous", "parallel", "coexisting"],
        antonyms: &["sequential", "serial", "consecutive"],
    },
    OfflineEntry {
        word: "consensus",
        phonetic: "/kənˈsɛnsəs/",
        pos: "noun",
        definition: "General agreement reached by a group.",
        example: "The reviewers reached consensus on the public API.",
        synonyms: &["agreement", "harmony", "accord", "unanimity"],
        antonyms: &["disagreement", "dissent", "conflict"],
    },
    OfflineEntry {
        word: "context",
        phonetic: "/ˈkɒntɛkst/",
        pos: "noun",
        definition: "The circumstances or surrounding information that clarify the meaning of something.",
        example: "Always include context when reporting an unexpected failure.",
        synonyms: &["background", "setting", "environment", "circumstance"],
        antonyms: &["isolation"],
    },
    OfflineEntry {
        word: "daemon",
        phonetic: "/ˈdiːmən/",
        pos: "noun",
        definition: "A background service process that runs continuously to handle system or user tasks.",
        example: "The launcher daemon indexes applications in the background.",
        synonyms: &["service", "background-process", "agent"],
        antonyms: &["foreground-app"],
    },
    OfflineEntry {
        word: "debug",
        phonetic: "/diːˈbʌɡ/",
        pos: "verb",
        definition: "To identify, trace, and remove errors from hardware or software.",
        example: "Deterministic logs make it far easier to debug race conditions.",
        synonyms: &["troubleshoot", "diagnose", "fix", "trace"],
        antonyms: &["break", "corrupt"],
    },
    OfflineEntry {
        word: "decouple",
        phonetic: "/diːˈkʌpəl/",
        pos: "verb",
        definition: "To separate interconnected components so they can evolve independently.",
        example: "Traits decouple core logic from platform-specific backends.",
        synonyms: &["separate", "detach", "isolate", "unbundle"],
        antonyms: &["couple", "entangle", "bind"],
    },
    OfflineEntry {
        word: "default",
        phonetic: "/dɪˈfɔːlt/",
        pos: "noun",
        definition: "A preselected value or behavior used automatically unless overridden.",
        example: "The default theme adapts automatically to system appearance.",
        synonyms: &["standard", "preset", "fallback", "baseline"],
        antonyms: &["override", "custom"],
    },
    OfflineEntry {
        word: "define",
        phonetic: "/dɪˈfaɪn/",
        pos: "verb",
        definition: "To state or describe the exact nature, scope, or meaning of something.",
        example: "Clear contracts define the boundaries between plugins and the host.",
        synonyms: &["explain", "specify", "describe", "clarify"],
        antonyms: &["obscure", "confuse", "blur"],
    },
    OfflineEntry {
        word: "delegate",
        phonetic: "/ˈdɛlɪɡeɪt/",
        pos: "verb",
        definition: "To entrust a task or responsibility to another person or component.",
        example: "The UI delegates search scoring to the core engine.",
        synonyms: &["assign", "entrust", "hand-off", "transfer"],
        antonyms: &["retain", "monopolize"],
    },
    OfflineEntry {
        word: "deterministic",
        phonetic: "/dɪˌtɜːrmɪˈnɪstɪk/",
        pos: "adjective",
        definition: "Always producing the exact same output given the same input and initial state.",
        example: "Injected clocks keep the state machine fully deterministic in tests.",
        synonyms: &["predictable", "reproducible", "repeatable"],
        antonyms: &["nondeterministic", "random", "unpredictable"],
    },
    OfflineEntry {
        word: "diligent",
        phonetic: "/ˈdɪlɪdʒənt/",
        pos: "adjective",
        definition: "Showing steady, careful, and conscientious effort in work.",
        example: "Diligent testing caught the edge case before release.",
        synonyms: &["thorough", "careful", "assiduous", "meticulous"],
        antonyms: &["careless", "negligent", "lazy"],
    },
    OfflineEntry {
        word: "eloquent",
        phonetic: "/ˈɛləkwənt/",
        pos: "adjective",
        definition: "Fluent, expressive, and persuasive in speaking or writing.",
        example: "Her eloquent summary convinced the whole committee.",
        synonyms: &["articulate", "expressive", "fluent", "persuasive"],
        antonyms: &["inarticulate", "halting", "tongue-tied"],
    },
    OfflineEntry {
        word: "empathy",
        phonetic: "/ˈɛmpəθi/",
        pos: "noun",
        definition: "The ability to understand and share the feelings and perspective of another.",
        example: "Great product design starts with empathy for daily workflows.",
        synonyms: &["compassion", "understanding", "sensitivity"],
        antonyms: &["apathy", "indifference", "callousness"],
    },
    OfflineEntry {
        word: "empirical",
        phonetic: "/ɪmˈpɪrɪkəl/",
        pos: "adjective",
        definition: "Based on observation, measurement, or experiment rather than pure theory.",
        example: "Optimization choices should rely on empirical profiling data.",
        synonyms: &["experimental", "observed", "practical", "evidence-based"],
        antonyms: &["theoretical", "speculative", "hypothetical"],
    },
    OfflineEntry {
        word: "encapsulate",
        phonetic: "/ɪnˈkæpsjʊleɪt/",
        pos: "verb",
        definition: "To enclose internal state or details behind a clean public boundary.",
        example: "The module encapsulates caching so callers never see stale handles.",
        synonyms: &["enclose", "contain", "bundle", "wrap"],
        antonyms: &["expose", "reveal", "leak"],
    },
    OfflineEntry {
        word: "ephemeral",
        phonetic: "/ɪˈfɛmərəl/",
        pos: "adjective",
        definition: "Lasting for only a very short time; transitory.",
        example: "Ephemeral session caches are wiped immediately on screen lock.",
        synonyms: &["fleeting", "transient", "temporary", "brief", "short-lived"],
        antonyms: &["permanent", "enduring", "lasting", "persistent"],
    },
    OfflineEntry {
        word: "ergonomic",
        phonetic: "/ˌɜːrɡəˈnɒmɪk/",
        pos: "adjective",
        definition: "Designed for efficiency, comfort, and ease of human use.",
        example: "Keyboard-first shortcuts make the launcher ergonomic.",
        synonyms: &["comfortable", "user-friendly", "intuitive", "efficient"],
        antonyms: &["awkward", "clumsy", "cumbersome"],
    },
    OfflineEntry {
        word: "explicit",
        phonetic: "/ɪkˈsplɪsɪt/",
        pos: "adjective",
        definition: "Stated clearly and in detail, leaving no room for doubt or guesswork.",
        example: "Network lookups require explicit opt-in from user preferences.",
        synonyms: &["clear", "direct", "unambiguous", "specific"],
        antonyms: &["implicit", "vague", "tacit", "ambiguous"],
    },
    OfflineEntry {
        word: "fast",
        phonetic: "/fæst/",
        pos: "adjective",
        definition: "Moving or capable of operating at high speed.",
        example: "Offline dictionary lookups return fast inline results.",
        synonyms: &["quick", "rapid", "swift", "speedy", "brisk"],
        antonyms: &["slow", "sluggish", "gradual"],
    },
    OfflineEntry {
        word: "felicity",
        phonetic: "/fəˈlɪsəti/",
        pos: "noun",
        definition: "Intense happiness, or the ability to find apt and pleasing expression.",
        example: "The essay stood out for its remarkable felicity of phrasing.",
        synonyms: &["bliss", "joy", "grace", "aptness"],
        antonyms: &["misery", "awkwardness", "gloom"],
    },
    OfflineEntry {
        word: "frugal",
        phonetic: "/ˈfruːɡəl/",
        pos: "adjective",
        definition: "Sparing or economical with resources such as money, memory, or energy.",
        example: "A frugal memory footprint keeps startup instantaneous.",
        synonyms: &["economical", "thrifty", "sparing", "lean"],
        antonyms: &["wasteful", "extravagant", "lavish"],
    },
    OfflineEntry {
        word: "happy",
        phonetic: "/ˈhæpi/",
        pos: "adjective",
        definition: "Feeling or showing pleasure, contentment, or joy.",
        example: "A reliable release left both users and engineers happy.",
        synonyms: &["joyful", "cheerful", "glad", "content", "delighted"],
        antonyms: &["sad", "unhappy", "miserable", "gloomy"],
    },
    OfflineEntry {
        word: "heuristic",
        phonetic: "/hjʊˈrɪstɪk/",
        pos: "noun",
        definition: "A practical rule of thumb that produces good solutions quickly without guaranteeing optimality.",
        example: "Prefix boosting is a simple heuristic for ranking launcher results.",
        synonyms: &["rule-of-thumb", "shortcut", "approximation"],
        antonyms: &["exact-proof", "exhaustive-search"],
    },
    OfflineEntry {
        word: "idempotent",
        phonetic: "/ˌaɪdɛmˈpoʊtənt/",
        pos: "adjective",
        definition: "Producing the same effect whether applied once or multiple times.",
        example: "Clearing an already empty cache is idempotent.",
        synonyms: &["repeatable", "invariant", "re-entrant"],
        antonyms: &["cumulative", "state-mutating"],
    },
    OfflineEntry {
        word: "immutable",
        phonetic: "/ɪˈmjuːtəbəl/",
        pos: "adjective",
        definition: "Unchanging over time or unable to be modified after creation.",
        example: "Snapshots are immutable so rendering never observes torn state.",
        synonyms: &["unchangeable", "fixed", "constant", "permanent"],
        antonyms: &["mutable", "changeable", "variable"],
    },
    OfflineEntry {
        word: "implicit",
        phonetic: "/ɪmˈplɪsɪt/",
        pos: "adjective",
        definition: "Suggested or understood without being directly stated.",
        example: "Avoid implicit side effects inside pure formatting helpers.",
        synonyms: &["implied", "tacit", "unspoken", "inferred"],
        antonyms: &["explicit", "stated", "overt"],
    },
    OfflineEntry {
        word: "inevitable",
        phonetic: "/ɪnˈɛvɪtəbəl/",
        pos: "adjective",
        definition: "Certain to happen; unavoidable.",
        example: "Transient network failures are inevitable in distributed systems.",
        synonyms: &["unavoidable", "certain", "inescapable", "assured"],
        antonyms: &["avoidable", "preventable", "uncertain"],
    },
    OfflineEntry {
        word: "interface",
        phonetic: "/ˈɪntərfeɪs/",
        pos: "noun",
        definition: "A shared boundary across which two systems or components exchange information.",
        example: "The plugin trait defines a minimal interface for built-in commands.",
        synonyms: &["boundary", "contract", "bridge", "surface"],
        antonyms: &["implementation", "internals"],
    },
    OfflineEntry {
        word: "invariant",
        phonetic: "/ɪnˈvɛəriənt/",
        pos: "noun",
        definition: "A property or condition that always holds true throughout execution.",
        example: "Session lock must maintain the invariant that no private data leaks.",
        synonyms: &["constant", "guarantee", "rule", "property"],
        antonyms: &["variable", "fluctuation"],
    },
    OfflineEntry {
        word: "iterate",
        phonetic: "/ˈɪtəreɪt/",
        pos: "verb",
        definition: "To repeat a process or refine a solution through successive cycles.",
        example: "Teams iterate rapidly once automated tests are fast.",
        synonyms: &["repeat", "refine", "cycle", "loop"],
        antonyms: &["halt", "stagnate"],
    },
    OfflineEntry {
        word: "laconic",
        phonetic: "/ləˈkɒnɪk/",
        pos: "adjective",
        definition: "Using very few words; concisely expressive to the point of seeming curt.",
        example: "His laconic reply contained only a single word: done.",
        synonyms: &["terse", "brief", "succinct", "concise"],
        antonyms: &["verbose", "loquacious", "wordy"],
    },
    OfflineEntry {
        word: "latency",
        phonetic: "/ˈleɪtənsi/",
        pos: "noun",
        definition: "The delay between initiating an action and observing its response.",
        example: "Keystroke latency should stay under a single display frame.",
        synonyms: &["delay", "lag", "wait-time"],
        antonyms: &["immediacy", "instantaneity"],
    },
    OfflineEntry {
        word: "legacy",
        phonetic: "/ˈlɛɡəsi/",
        pos: "adjective",
        definition: "Relating to older systems or formats maintained for compatibility.",
        example: "The parser supports both legacy vCard 3.0 and modern 4.0 files.",
        synonyms: &["inherited", "older", "traditional", "historic"],
        antonyms: &["modern", "new", "cutting-edge"],
    },
    OfflineEntry {
        word: "lucid",
        phonetic: "/ˈluːsɪd/",
        pos: "adjective",
        definition: "Expressed clearly and effortlessly easy to understand.",
        example: "The architecture note gave a lucid explanation of lock epochs.",
        synonyms: &["clear", "coherent", "intelligible", "transparent"],
        antonyms: &["obscure", "muddled", "confusing"],
    },
    OfflineEntry {
        word: "mitigate",
        phonetic: "/ˈmɪtɪɡeɪt/",
        pos: "verb",
        definition: "To make something less severe, harmful, or painful.",
        example: "Strict output caps mitigate denial-of-service risks from huge files.",
        synonyms: &["reduce", "alleviate", "lessen", "soften"],
        antonyms: &["aggravate", "worsen", "intensify"],
    },
    OfflineEntry {
        word: "modular",
        phonetic: "/ˈmɒdjʊlər/",
        pos: "adjective",
        definition: "Composed of independent, interchangeable units that combine flexibly.",
        example: "A modular plugin architecture simplifies maintenance.",
        synonyms: &["composable", "structured", "interchangeable"],
        antonyms: &["monolithic", "inseparable"],
    },
    OfflineEntry {
        word: "mutable",
        phonetic: "/ˈmjuːtəbəl/",
        pos: "adjective",
        definition: "Capable of being changed or modified.",
        example: "Keep shared mutable state behind a short-lived lock.",
        synonyms: &["changeable", "modifiable", "variable", "alterable"],
        antonyms: &["immutable", "fixed", "constant"],
    },
    OfflineEntry {
        word: "nuance",
        phonetic: "/ˈnjuːɑːns/",
        pos: "noun",
        definition: "A subtle distinction or variation in meaning, tone, or behavior.",
        example: "Platform shortcuts have subtle nuance across macOS and Linux.",
        synonyms: &["subtlety", "shade", "distinction", "refinement"],
        antonyms: &["bluntness", "obviousness"],
    },
    OfflineEntry {
        word: "obsolete",
        phonetic: "/ˌɒbsəˈliːt/",
        pos: "adjective",
        definition: "No longer produced or used; out of date.",
        example: "The migration removed obsolete configuration keys.",
        synonyms: &["outdated", "antiquated", "deprecated", "archaic"],
        antonyms: &["current", "modern", "up-to-date"],
    },
    OfflineEntry {
        word: "opaque",
        phonetic: "/oʊˈpeɪk/",
        pos: "adjective",
        definition: "Not transparent; difficult to see through or understand.",
        example: "Catalog payloads are opaque to the host and validated by the plugin.",
        synonyms: &["obscure", "cloudy", "impenetrable", "cryptic"],
        antonyms: &["transparent", "clear", "lucid"],
    },
    OfflineEntry {
        word: "optimize",
        phonetic: "/ˈɒptɪmaɪz/",
        pos: "verb",
        definition: "To make as effective, fast, or resource-efficient as possible.",
        example: "Measure first, then optimize the hottest path.",
        synonyms: &["improve", "tune", "streamline", "refine"],
        antonyms: &["degrade", "bloat", "worsen"],
    },
    OfflineEntry {
        word: "paradigm",
        phonetic: "/ˈpærədaɪm/",
        pos: "noun",
        definition: "A typical pattern, model, or conceptual framework for solving problems.",
        example: "Declarative views follow a unidirectional data-flow paradigm.",
        synonyms: &["model", "pattern", "framework", "archetype"],
        antonyms: &["anomaly", "exception"],
    },
    OfflineEntry {
        word: "parse",
        phonetic: "/pɑːrs/",
        pos: "verb",
        definition: "To analyze a string or data stream into structured syntactic components.",
        example: "The vCard reader unfolds lines before it begins to parse properties.",
        synonyms: &["analyze", "decode", "interpret", "tokenize"],
        antonyms: &["serialize", "encode", "format"],
    },
    OfflineEntry {
        word: "pragmatic",
        phonetic: "/præɡˈmætɪk/",
        pos: "adjective",
        definition: "Dealing with problems sensibly and realistically based on practical considerations.",
        example: "Shipping an offline lexicon first is a pragmatic choice.",
        synonyms: &["practical", "realistic", "sensible", "down-to-earth"],
        antonyms: &["idealistic", "impractical", "dogmatic"],
    },
    OfflineEntry {
        word: "prolific",
        phonetic: "/prəˈlɪfɪk/",
        pos: "adjective",
        definition: "Producing abundant works, results, or ideas.",
        example: "She was a prolific author of technical guides.",
        synonyms: &["productive", "fertile", "abundant", "creative"],
        antonyms: &["unproductive", "barren", "scarce"],
    },
    OfflineEntry {
        word: "redundant",
        phonetic: "/rɪˈdʌndənt/",
        pos: "adjective",
        definition: "No longer needed or duplicating something already present.",
        example: "Deduplication removes redundant camera device nodes.",
        synonyms: &["superfluous", "unnecessary", "duplicate", "excess"],
        antonyms: &["essential", "necessary", "indispensable"],
    },
    OfflineEntry {
        word: "refactor",
        phonetic: "/riːˈfæktər/",
        pos: "verb",
        definition: "To restructure existing code to improve clarity or maintainability without changing behavior.",
        example: "Refactor the parser into small pure functions with unit tests.",
        synonyms: &["restructure", "clean-up", "reorganize", "simplify"],
        antonyms: &["complicate", "tangle"],
    },
    OfflineEntry {
        word: "resilient",
        phonetic: "/rɪˈzɪljənt/",
        pos: "adjective",
        definition: "Able to withstand or recover quickly from difficult conditions or faults.",
        example: "Resilient plugins handle missing binaries gracefully.",
        synonyms: &["tough", "durable", "robust", "adaptable", "hardy"],
        antonyms: &["fragile", "brittle", "vulnerable"],
    },
    OfflineEntry {
        word: "robust",
        phonetic: "/roʊˈbʌst/",
        pos: "adjective",
        definition: "Strong, sturdy, and able to handle unexpected inputs without failing.",
        example: "Strict input validation makes URI handlers robust.",
        synonyms: &["sturdy", "strong", "resilient", "reliable", "solid"],
        antonyms: &["weak", "fragile", "flimsy"],
    },
    OfflineEntry {
        word: "salient",
        phonetic: "/ˈseɪliənt/",
        pos: "adjective",
        definition: "Most noticeable, prominent, or important.",
        example: "Highlight the most salient facts in the detail header.",
        synonyms: &["prominent", "notable", "striking", "key", "conspicuous"],
        antonyms: &["obscure", "inconspicuous", "minor"],
    },
    OfflineEntry {
        word: "scalable",
        phonetic: "/ˈskeɪləbəl/",
        pos: "adjective",
        definition: "Capable of handling growing workloads smoothly without losing performance.",
        example: "Bounded caches keep memory usage scalable across large directories.",
        synonyms: &["extensible", "expandable", "adaptable"],
        antonyms: &["rigid", "limited", "bottlenecked"],
    },
    OfflineEntry {
        word: "semantic",
        phonetic: "/sɪˈmæntɪk/",
        pos: "adjective",
        definition: "Relating to meaning in language, logic, or code.",
        example: "Semantic action names clarify intent better than positional indices.",
        synonyms: &["meaning-based", "linguistic", "conceptual"],
        antonyms: &["syntactic", "superficial"],
    },
    OfflineEntry {
        word: "serendipity",
        phonetic: "/ˌsɛrənˈdɪpəti/",
        pos: "noun",
        definition: "The occurrence of finding valuable or agreeable things unexpectedly by chance.",
        example: "Discovering a hidden shortcut while browsing docs was pure serendipity.",
        synonyms: &["chance", "fortune", "luck", "happy-accident"],
        antonyms: &["misfortune", "design", "calculation"],
    },
    OfflineEntry {
        word: "simple",
        phonetic: "/ˈsɪmpəl/",
        pos: "adjective",
        definition: "Easily understood or done; presenting no unnecessary complexity.",
        example: "Simple protocols are easier to audit and maintain.",
        synonyms: &["plain", "straightforward", "clear", "uncomplicated", "easy"],
        antonyms: &["complex", "complicated", "intricate", "difficult"],
    },
    OfflineEntry {
        word: "succinct",
        phonetic: "/səkˈsɪŋkt/",
        pos: "adjective",
        definition: "Briefly and clearly expressed without wasted words.",
        example: "Inline answers should present a succinct one-line definition.",
        synonyms: &["concise", "brief", "terse", "compact", "crisp"],
        antonyms: &["verbose", "lengthy", "wordy", "prolix"],
    },
    OfflineEntry {
        word: "synchronous",
        phonetic: "/ˈsɪŋkrənəs/",
        pos: "adjective",
        definition: "Occurring at the same time; waiting for one step to finish before starting the next.",
        example: "Synchronous lookups must finish well within the frame budget.",
        synonyms: &["simultaneous", "coordinated", "blocking"],
        antonyms: &["asynchronous", "non-blocking"],
    },
    OfflineEntry {
        word: "synonym",
        phonetic: "/ˈsɪnənɪm/",
        pos: "noun",
        definition: "A word or phrase having the same or nearly the same meaning as another.",
        example: "Concise is a close synonym of succinct.",
        synonyms: &["equivalent", "substitute", "alternate"],
        antonyms: &["antonym", "opposite"],
    },
    OfflineEntry {
        word: "tacit",
        phonetic: "/ˈtæsɪt/",
        pos: "adjective",
        definition: "Understood or implied without being openly expressed.",
        example: "There was tacit agreement to keep dependencies minimal.",
        synonyms: &["implicit", "unspoken", "understood", "unvoiced"],
        antonyms: &["explicit", "spoken", "declared"],
    },
    OfflineEntry {
        word: "tenacious",
        phonetic: "/təˈneɪʃəs/",
        pos: "adjective",
        definition: "Persistent and determined; holding firmly to a purpose.",
        example: "Tenacious debugging eventually exposed the subtle race.",
        synonyms: &["persistent", "determined", "resolute", "steadfast"],
        antonyms: &["irresolute", "yielding", "half-hearted"],
    },
    OfflineEntry {
        word: "terse",
        phonetic: "/tɜːrs/",
        pos: "adjective",
        definition: "Sparing in the use of words; concise and to the point.",
        example: "Status HUD messages work best when they are terse.",
        synonyms: &["concise", "brief", "succinct", "laconic"],
        antonyms: &["verbose", "wordy", "long-winded"],
    },
    OfflineEntry {
        word: "throughput",
        phonetic: "/ˈθruːpʊt/",
        pos: "noun",
        definition: "The amount of material, work, or data processed in a given period.",
        example: "Batching disk reads doubled indexing throughput.",
        synonyms: &["output", "capacity", "bandwidth", "rate"],
        antonyms: &["bottleneck", "stall"],
    },
    OfflineEntry {
        word: "transient",
        phonetic: "/ˈtrænziənt/",
        pos: "adjective",
        definition: "Lasting only for a short time; impermanent.",
        example: "Transient errors often resolve on a subsequent user retry.",
        synonyms: &["temporary", "ephemeral", "brief", "fleeting"],
        antonyms: &["permanent", "persistent", "lasting"],
    },
    OfflineEntry {
        word: "ubiquitous",
        phonetic: "/juːˈbɪkwɪtəs/",
        pos: "adjective",
        definition: "Present, appearing, or found everywhere.",
        example: "UTF-8 has become ubiquitous across modern operating systems.",
        synonyms: &["omnipresent", "pervasive", "universal", "everywhere"],
        antonyms: &["rare", "scarce", "uncommon"],
    },
    OfflineEntry {
        word: "validate",
        phonetic: "/ˈvælɪdeɪt/",
        pos: "verb",
        definition: "To check or prove the accuracy, legality, or soundness of something.",
        example: "Validate every word before passing it to an external process.",
        synonyms: &["verify", "confirm", "authenticate", "check"],
        antonyms: &["invalidate", "refute", "disprove"],
    },
    OfflineEntry {
        word: "verbose",
        phonetic: "/vɜːrˈboʊs/",
        pos: "adjective",
        definition: "Using or expressed in more words than are needed.",
        example: "Trim verbose descriptions so results fit cleanly in one row.",
        synonyms: &["wordy", "long-winded", "prolix", "rambling"],
        antonyms: &["concise", "succinct", "terse", "brief"],
    },
    OfflineEntry {
        word: "versatile",
        phonetic: "/ˈvɜːrsətaɪl/",
        pos: "adjective",
        definition: "Able to adapt or be adapted to many different functions or activities.",
        example: "A versatile search command handles definitions, synonyms, and antonyms.",
        synonyms: &["adaptable", "flexible", "multipurpose", "resourceful"],
        antonyms: &["inflexible", "limited", "specialized"],
    },
    OfflineEntry {
        word: "volatile",
        phonetic: "/ˈvɒlətaɪl/",
        pos: "adjective",
        definition: "Liable to change rapidly and unpredictably.",
        example: "Avoid storing secrets in volatile logs or crash dumps.",
        synonyms: &["unstable", "unpredictable", "changeable", "fickle"],
        antonyms: &["stable", "steady", "constant", "predictable"],
    },
];

/// Validate a single English lookup word: 2..=40 ASCII alphabetic/hyphen chars,
/// no leading/trailing/double hyphens, no whitespace or path characters.
pub(crate) fn is_valid_word(word: &str) -> bool {
    let bytes = word.as_bytes();
    (2..=40).contains(&bytes.len())
        && !bytes.starts_with(b"-")
        && !bytes.ends_with(b"-")
        && !word.contains("--")
        && bytes.iter().all(|b| b.is_ascii_alphabetic() || *b == b'-')
}

fn lookup_offline(word: &str) -> Option<Entry> {
    let lower = word.to_ascii_lowercase();
    OFFLINE_LEXICON
        .iter()
        .find(|entry| entry.word == lower)
        .map(OfflineEntry::to_entry)
}

fn prefix_offline(prefix: &str, limit: usize) -> Vec<Entry> {
    let lower = prefix.to_ascii_lowercase();
    OFFLINE_LEXICON
        .iter()
        .filter(|entry| entry.word.starts_with(&lower))
        .take(limit)
        .map(OfflineEntry::to_entry)
        .collect()
}

/// Parse a Free Dictionary API (`api.dictionaryapi.dev/api/v2/entries/en/<word>`) JSON response.
pub(crate) fn parse_free_dictionary_json(bytes: &[u8]) -> Option<Entry> {
    #[derive(serde::Deserialize)]
    struct ApiPhonetic {
        text: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct ApiDefinition {
        definition: String,
        example: Option<String>,
        #[serde(default)]
        synonyms: Vec<String>,
        #[serde(default)]
        antonyms: Vec<String>,
    }
    #[derive(serde::Deserialize)]
    struct ApiMeaning {
        #[serde(rename = "partOfSpeech")]
        part_of_speech: Option<String>,
        #[serde(default)]
        definitions: Vec<ApiDefinition>,
        #[serde(default)]
        synonyms: Vec<String>,
        #[serde(default)]
        antonyms: Vec<String>,
    }
    #[derive(serde::Deserialize)]
    struct ApiEntry {
        word: String,
        phonetic: Option<String>,
        #[serde(default)]
        phonetics: Vec<ApiPhonetic>,
        #[serde(default)]
        meanings: Vec<ApiMeaning>,
    }

    let entries: Vec<ApiEntry> = serde_json::from_slice(bytes).ok()?;
    let first = entries.first()?;
    let word = first.word.trim().to_owned();
    if word.is_empty() {
        return None;
    }

    let mut phonetic = first
        .phonetic
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if phonetic.is_none() {
        phonetic = entries
            .iter()
            .flat_map(|e| e.phonetics.iter())
            .filter_map(|p| p.text.as_deref())
            .map(str::trim)
            .find(|s| !s.is_empty())
            .map(str::to_owned);
    }

    let mut meanings = Vec::new();
    for entry in entries.into_iter().take(4) {
        if !entry.word.trim().eq_ignore_ascii_case(&word) {
            continue;
        }
        for raw_meaning in entry.meanings {
            if meanings.len() >= 12 {
                break;
            }
            let pos = raw_meaning
                .part_of_speech
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("term")
                .to_owned();
            let mut definitions = Vec::new();
            let mut synonyms = Vec::new();
            let mut antonyms = Vec::new();
            let mut seen_syn = HashSet::new();
            let mut seen_ant = HashSet::new();

            for syn in raw_meaning.synonyms {
                let s = syn.trim();
                if !s.is_empty() && seen_syn.insert(s.to_ascii_lowercase()) {
                    synonyms.push(s.to_owned());
                }
            }
            for ant in raw_meaning.antonyms {
                let a = ant.trim();
                if !a.is_empty() && seen_ant.insert(a.to_ascii_lowercase()) {
                    antonyms.push(a.to_owned());
                }
            }

            for raw_def in raw_meaning.definitions.into_iter().take(8) {
                let text = raw_def.definition.trim();
                if !text.is_empty() {
                    let example = raw_def
                        .example
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    definitions.push(Definition {
                        text: text.to_owned(),
                        example,
                    });
                }
                for syn in raw_def.synonyms {
                    let s = syn.trim();
                    if !s.is_empty() && seen_syn.insert(s.to_ascii_lowercase()) {
                        synonyms.push(s.to_owned());
                    }
                }
                for ant in raw_def.antonyms {
                    let a = ant.trim();
                    if !a.is_empty() && seen_ant.insert(a.to_ascii_lowercase()) {
                        antonyms.push(a.to_owned());
                    }
                }
            }

            if !definitions.is_empty() {
                meanings.push(Meaning {
                    part_of_speech: pos,
                    definitions,
                    synonyms,
                    antonyms,
                });
            }
        }
    }

    if meanings.is_empty() {
        return None;
    }

    Some(Entry {
        word: word.to_owned(),
        phonetic,
        meanings,
        source: "Free Dictionary API".into(),
    })
}

pub(super) fn run_bounded_cmd(
    mut cmd: Command,
    timeout: Duration,
    cancelled: &dyn Fn() -> bool,
) -> Option<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    runtime.block_on(async {
        if cancelled() {
            return None;
        }
        let mut cmd = tokio::process::Command::from(cmd);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.kill_on_drop(true).spawn().ok()?;
        #[cfg(unix)]
        let group = child
            .id()
            .and_then(|pid| rustix::process::Pid::from_raw(pid as i32));
        let stdout = child.stdout.take()?;
        let mut output = Vec::new();
        let mut reaped = false;
        let result = tokio::select! {
            res = async {
                let mut reader = stdout.take(MAX_HTTP_BYTES as u64 + 1);
                reader.read_to_end(&mut output).await.ok()?;
                if output.len() > MAX_HTTP_BYTES {
                    return None;
                }
                let status = child.wait().await.ok()?;
                reaped = true;
                status.success().then_some(output)
            } => res,
            _ = tokio::time::sleep(timeout) => None,
            _ = async {
                while !cancelled() {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            } => None,
        };
        if !reaped && child.id().is_some() {
            #[cfg(unix)]
            if let Some(group) = group {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _ = child.kill().await;
        }
        result
    })
}

fn find_system_bin(name: &str) -> Option<PathBuf> {
    SYSTEM_BIN_DIRS
        .iter()
        .map(|dir| Path::new(dir).join(name))
        .find(|path| path.is_file())
}

fn lookup_macos_dictionary(word: &str, cancelled: &dyn Fn() -> bool) -> Option<Entry> {
    if !is_valid_word(word) || !Path::new("/usr/bin/osascript").is_file() {
        return None;
    }
    // Static JXA bridge invoking CoreServices DCSCopyTextDefinition; word passed only via argv.
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args([
        "-l",
        "JavaScript",
        "-e",
        r#"
ObjC.import('CoreServices');
function run(argv) {
    const word = argv[0];
    const range = $.CFRangeMake(0, word.length);
    const def = $.DCSCopyTextDefinition(null, $(word), range);
    if (!def) return '';
    return ObjC.unwrap(def);
}
"#,
        "--",
        word,
    ]);
    let bytes = run_bounded_cmd(cmd, Duration::from_secs(3), cancelled)?;
    let text = String::from_utf8(bytes).ok()?;
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return None;
    }
    Some(Entry {
        word: word.to_owned(),
        phonetic: None,
        meanings: vec![Meaning {
            part_of_speech: "dictionary".into(),
            definitions: vec![Definition {
                text: cleaned.to_owned(),
                example: None,
            }],
            synonyms: Vec::new(),
            antonyms: Vec::new(),
        }],
        source: "macOS Dictionary".into(),
    })
}

fn dict_command(bin: &Path, word: &str) -> Command {
    let mut cmd = Command::new(bin);
    // Never fall back to a user-configured or public DICT server.
    cmd.args(["-h", "127.0.0.1", "-p", "2628", "--", word]);
    cmd
}

fn lookup_dict_cli(word: &str, cancelled: &dyn Fn() -> bool) -> Option<Entry> {
    if !is_valid_word(word) {
        return None;
    }
    let bin = find_system_bin("dict")?;
    let cmd = dict_command(&bin, word);
    let bytes = run_bounded_cmd(cmd, Duration::from_secs(3), cancelled)?;
    let text = String::from_utf8_lossy(&bytes);
    let definition: String = text
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("From ")
                && !line.ends_with("definitions found")
                && !line.ends_with("definition found")
        })
        .take(6)
        .collect::<Vec<_>>()
        .join(" ");
    if definition.is_empty() {
        return None;
    }
    Some(Entry {
        word: word.to_owned(),
        phonetic: None,
        meanings: vec![Meaning {
            part_of_speech: "dictionary".into(),
            definitions: vec![Definition {
                text: definition,
                example: None,
            }],
            synonyms: Vec::new(),
            antonyms: Vec::new(),
        }],
        source: "dict".into(),
    })
}

fn lookup_online_api(word: &str, cancelled: &dyn Fn() -> bool) -> Option<Entry> {
    if !is_valid_word(word) {
        return None;
    }
    let url = format!(
        "https://api.dictionaryapi.dev/api/v2/entries/en/{}",
        word.to_ascii_lowercase()
    );
    let mut cmd = curl_command();
    cmd.args([
        "--silent",
        "--fail",
        "--proto",
        "=https",
        "--connect-timeout",
        "3",
        "--max-time",
        "5",
        "--",
        &url,
    ]);
    let bytes = run_bounded_cmd(cmd, Duration::from_secs(6), cancelled)?;
    parse_free_dictionary_json(&bytes)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InlineIntent {
    Define,
    Synonyms,
    Antonyms,
}

fn parse_inline_intent(query: &str) -> Option<(InlineIntent, &str)> {
    let trimmed = query.trim();
    let (prefix, rest) = trimmed.split_once(char::is_whitespace)?;
    let word = rest.trim();
    if !is_valid_word(word) {
        return None;
    }
    let intent = match prefix.to_ascii_lowercase().as_str() {
        "define" => InlineIntent::Define,
        "synonym" | "synonyms" => InlineIntent::Synonyms,
        "antonym" | "antonyms" => InlineIntent::Antonyms,
        _ => return None,
    };
    Some((intent, word))
}

fn root_command() -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title: TITLE.into(),
        subtitle: Some("Look up definitions, synonyms and antonyms".into()),
        keywords: vec![
            "define".into(),
            "synonym".into(),
            "synonyms".into(),
            "antonym".into(),
            "antonyms".into(),
            "dictionary".into(),
            "thesaurus".into(),
            "meaning".into(),
        ],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Symbol("book-open".into()),
        actions: vec![ActionNode {
            id: ActionId("search".into()),
            title: TITLE.into(),
            shortcut: Some("Enter".into()),
            destructive: false,
            section: None,
        }],
        payload: BTreeMap::new(),
    }
}

fn entry_to_catalog(entry: &Entry) -> CatalogEntry {
    let (pos, primary_def) = entry.primary_definition().unwrap_or(("", ""));
    let synonyms = entry.all_synonyms();
    let synonyms_joined = synonyms.join(", ");
    let title = if let Some(phonetic) = &entry.phonetic {
        format!("{}  {phonetic}", entry.word)
    } else {
        entry.word.clone()
    };
    let subtitle = if pos.is_empty() {
        primary_def.to_owned()
    } else {
        format!("({pos}) {primary_def}")
    };

    let mut payload = BTreeMap::new();
    payload.insert("word".into(), entry.word.clone());
    payload.insert("definition".into(), primary_def.to_owned());
    payload.insert("synonyms".into(), synonyms_joined);
    payload.insert("antonyms".into(), entry.all_antonyms().join(", "));
    payload.insert("source".into(), entry.source.clone());
    if let Some(phonetic) = &entry.phonetic {
        payload.insert("phonetic".into(), phonetic.clone());
    }
    payload.insert("markdown".into(), entry.detail_markdown());

    let mut actions = vec![ActionNode {
        id: ActionId("copy-definition".into()),
        title: "Copy Definition".into(),
        shortcut: Some("Enter".into()),
        destructive: false,
        section: None,
    }];
    if !synonyms.is_empty() {
        actions.push(ActionNode {
            id: ActionId("copy-synonyms".into()),
            title: "Copy Synonyms".into(),
            shortcut: Some("Mod+Enter".into()),
            destructive: false,
            section: None,
        });
    }
    actions.push(ActionNode {
        id: ActionId("detail".into()),
        title: "View Full Entry".into(),
        shortcut: synonyms.is_empty().then(|| "Mod+Enter".into()),
        destructive: false,
        section: (!synonyms.is_empty()).then(|| "Details".into()),
    });
    actions.extend([
        result_action("paste-definition", "Paste Definition"),
        result_action("copy-word", "Copy Word"),
        result_action("copy-markdown", "Copy Full Entry as Markdown"),
    ]);
    if !payload["antonyms"].is_empty() {
        actions.push(result_action("copy-antonyms", "Copy Antonyms"));
    }
    if entry.phonetic.as_ref().is_some_and(|s| !s.is_empty()) {
        actions.push(result_action("copy-phonetic", "Copy Pronunciation"));
    }

    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title,
        subtitle: Some(subtitle),
        keywords: Vec::new(),
        category: "Dictionary".into(),
        priority: 10,
        icon: IconSpec::Symbol("book-open".into()),
        actions,
        payload,
    }
}

struct Dictionary {
    online: bool,
    backend: Arc<dyn PlatformBackend>,
    cache: Mutex<HashMap<String, Option<Entry>>>,
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    let online = config
        .plugin_overrides
        .get(ID)
        .and_then(|o| o.preferences.get("online"))
        .is_some_and(|v| v == "true");
    Box::new(Dictionary {
        online,
        backend,
        cache: Mutex::default(),
    })
}

impl Dictionary {
    fn lookup_external(&self, word: &str, cancelled: &dyn Fn() -> bool) -> Option<Entry> {
        let key = word.to_ascii_lowercase();
        if let Some(cached) = self.cache.lock().unwrap().get(&key) {
            return cached.clone();
        }
        if cancelled() || self.backend.is_session_locked() {
            return None;
        }
        let system_entry = match self.backend.profile() {
            OsProfile::Macos => lookup_macos_dictionary(&key, cancelled),
            OsProfile::LinuxX11
            | OsProfile::LinuxWaylandGnome
            | OsProfile::LinuxWaylandLayerShell => lookup_dict_cli(&key, cancelled),
            OsProfile::Windows => None,
        };
        let resolved = if system_entry.is_some() {
            system_entry
        } else if self.online && !cancelled() && !self.backend.is_session_locked() {
            lookup_online_api(&key, cancelled)
        } else {
            None
        };
        if !cancelled() && !self.backend.is_session_locked() {
            let mut cache = self.cache.lock().unwrap();
            if cache.len() >= MAX_CACHE_ENTRIES {
                cache.clear();
            }
            cache.insert(key, resolved.clone());
        }
        resolved
    }
}

impl BuiltinPlugin for Dictionary {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            TITLE,
            "Look up definitions, synonyms and antonyms",
            vec![
                CommandContribution {
                    id: "inline".into(),
                    title: "Inline Dictionary & Thesaurus".into(),
                    subtitle: None,
                    mode: CommandMode::InlineProvider,
                    keywords: vec![
                        "define".into(),
                        "synonym".into(),
                        "synonyms".into(),
                        "antonym".into(),
                        "antonyms".into(),
                    ],
                    prefix: None,
                    interval_secs: None,
                    arguments: vec![],
                    preferences: vec![],
                },
                CommandContribution {
                    id: "search".into(),
                    title: TITLE.into(),
                    subtitle: Some("Look up definitions, synonyms and antonyms".into()),
                    mode: CommandMode::View,
                    keywords: root_command().keywords,
                    prefix: None,
                    interval_secs: None,
                    arguments: vec![],
                    preferences: vec![],
                },
            ],
        );
        manifest.preferences = vec![PreferenceSpec {
            name: "online".into(),
            title: "Online dictionary lookup".into(),
            description: "Query api.dictionaryapi.dev over HTTPS when a word is not found offline"
                .into(),
            kind: PreferenceKind::Checkbox,
            required: false,
            default_value: Some("false".into()),
        }];
        manifest.capabilities.clipboard_write = true;
        match self.backend.profile() {
            OsProfile::Macos => manifest.capabilities.exec_binaries.push("osascript".into()),
            OsProfile::LinuxX11
            | OsProfile::LinuxWaylandGnome
            | OsProfile::LinuxWaylandLayerShell => {
                manifest.capabilities.exec_binaries.push("dict".into());
            }
            OsProfile::Windows => {}
        }
        if self.online {
            manifest.capabilities.exec_binaries.push("curl".into());
            manifest
                .capabilities
                .network_domains
                .push("api.dictionaryapi.dev".into());
        }
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![root_command()]
    }

    fn clear_session(&self) {
        self.cache.lock().unwrap().clear();
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.dictionary:search" && action == "search").then_some(PLACEHOLDER)
    }

    fn inline_query(&self, query: &str, _: SimWallTime) -> Option<InlineProviderResult> {
        if self.backend.is_session_locked() {
            self.clear_session();
            return None;
        }
        let (intent, raw_word) = parse_inline_intent(query)?;
        let entry = lookup_offline(raw_word)?;
        let (title, subtitle, tag, copy_value) = match intent {
            InlineIntent::Define => {
                let (pos, def) = entry.primary_definition()?;
                let title = format!("{} ({pos}) — {def}", entry.word);
                let subtitle = entry
                    .phonetic
                    .as_ref()
                    .map(|p| format!("{} {p}", entry.word))
                    .unwrap_or_else(|| format!("define {}", entry.word));
                (title, subtitle, "Definition", def.to_owned())
            }
            InlineIntent::Synonyms => {
                let syns = entry.all_synonyms();
                if syns.is_empty() {
                    return None;
                }
                let joined = syns.join(", ");
                (
                    joined.clone(),
                    format!("Synonyms for {}", entry.word),
                    "Synonyms",
                    joined,
                )
            }
            InlineIntent::Antonyms => {
                let ants = entry.all_antonyms();
                if ants.is_empty() {
                    return None;
                }
                let joined = ants.join(", ");
                (
                    joined.clone(),
                    format!("Antonyms for {}", entry.word),
                    "Antonyms",
                    joined,
                )
            }
        };

        let mut answer = InlineProviderResult {
            plugin_id: PluginId::new(ID),
            item: ListItem {
                id: ItemId(format!("inline:{ID}")),
                stable_key: StableCommandKey::new(ID, "inline"),
                title,
                subtitle: Some(subtitle),
                icon: IconSpec::Symbol("book-open".into()),
                accessories: vec![Accessory {
                    text: tag.into(),
                    tag: true,
                }],
                actions: vec![
                    ActionNode {
                        id: ActionId("copy".into()),
                        title: format!("Copy {tag}"),
                        shortcut: Some("Enter".into()),
                        destructive: false,
                        section: None,
                    },
                    ActionNode {
                        id: ActionId("paste".into()),
                        title: format!("Paste {tag}"),
                        shortcut: Some("Mod+Enter".into()),
                        destructive: false,
                        section: None,
                    },
                ],
            },
            copy_value,
            action_values: BTreeMap::new(),
        };
        alternate_value(&mut answer, "copy-word", "Copy Word", &entry.word);
        if let Some((_, definition)) = entry.primary_definition() {
            alternate_value(&mut answer, "copy-definition", "Copy Definition", definition);
        }
        alternate_value(&mut answer, "copy-synonyms", "Copy Synonyms", &entry.all_synonyms().join(", "));
        alternate_value(&mut answer, "copy-antonyms", "Copy Antonyms", &entry.all_antonyms().join(", "));
        Some(answer)
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if self.backend.is_session_locked() {
            self.clear_session();
            return Ok(Vec::new());
        }
        if limit == 0 || cancelled() {
            return Ok(Vec::new());
        }
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let word = parse_inline_intent(trimmed)
            .map(|(_, w)| w)
            .unwrap_or(trimmed);
        if !is_valid_word(word) {
            return Ok(Vec::new());
        }

        let limit = limit.min(50);
        let mut results = Vec::new();
        let mut seen = HashSet::new();

        if let Some(exact) = lookup_offline(word) {
            seen.insert(exact.word.to_ascii_lowercase());
            results.push(entry_to_catalog(&exact));
        } else if let Some(external) = self.lookup_external(word, cancelled) {
            if cancelled() || self.backend.is_session_locked() {
                if self.backend.is_session_locked() {
                    self.clear_session();
                }
                return Ok(Vec::new());
            }
            seen.insert(external.word.to_ascii_lowercase());
            results.push(entry_to_catalog(&external));
        }

        for candidate in prefix_offline(word, limit) {
            if results.len() >= limit || cancelled() {
                break;
            }
            if seen.insert(candidate.word.to_ascii_lowercase()) {
                results.push(entry_to_catalog(&candidate));
            }
        }

        Ok(results)
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        if self.backend.is_session_locked() {
            self.clear_session();
            return PluginActionOutcome::Error("Session locked".into());
        }
        if key.as_str() != "builtin.dictionary:search" {
            return PluginActionOutcome::Error("Unknown dictionary command".into());
        }
        if payload.is_empty()
            && let Some(placeholder) = self.search_placeholder(key, action)
        {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        match action {
            "paste-definition" | "copy-definition" | "copy-synonyms" | "copy-word"
            | "copy-antonyms" | "copy-phonetic" | "copy-markdown" => {
                let field = action.split_once('-').unwrap().1;
                let Some(text) = payload.get(field).filter(|s| !s.is_empty()).cloned() else {
                    return PluginActionOutcome::Error("Dictionary field unavailable".into());
                };
                if action == "paste-definition" {
                    return PluginActionOutcome::PasteToOrigin {
                        text,
                        hud: None,
                        hide_overlay: true,
                    };
                }
                PluginActionOutcome::CopyToClipboard {
                    text,
                    concealed: false,
                    hud: Some("Copied to Clipboard".into()),
                    hide_overlay: true,
                }
            }
            "detail" => {
                let Some(word) = payload.get("word").filter(|s| !s.is_empty()) else {
                    return PluginActionOutcome::Error("Missing dictionary entry".into());
                };
                let markdown = payload
                    .get("markdown")
                    .cloned()
                    .unwrap_or_else(|| format!("# {word}\n"));
                let mut metadata = Vec::new();
                if let Some(phonetic) = payload.get("phonetic").filter(|s| !s.is_empty()) {
                    metadata.push(("Phonetic".into(), phonetic.clone()));
                }
                if let Some(source) = payload.get("source").filter(|s| !s.is_empty()) {
                    metadata.push(("Source".into(), source.clone()));
                }
                PluginActionOutcome::PushDetail {
                    title: word.clone(),
                    markdown,
                    metadata,
                }
            }
            _ => PluginActionOutcome::Error("Invalid dictionary action".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;

    fn configured(online: bool, backend: Arc<MockPlatformBackend>) -> Box<dyn BuiltinPlugin> {
        let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
        if online {
            cfg.plugin_overrides
                .entry(ID.into())
                .or_default()
                .preferences
                .insert("online".into(), "true".into());
        }
        plugin(&cfg, backend)
    }

    #[test]
    fn inline_define_synonym_and_antonym_work() {
        let backend = Arc::new(MockPlatformBackend::default());
        let p = configured(false, backend);

        let def = p
            .inline_query("define ephemeral", SimWallTime(0))
            .expect("ephemeral should resolve offline");
        assert_eq!(def.plugin_id.as_str(), ID);
        assert_eq!(def.item.stable_key.as_str(), "builtin.dictionary:inline");
        assert!(def.item.title.contains("ephemeral"));
        assert!(def.copy_value.contains("short time"));
        assert_eq!(def.action_values["copy-word"], "ephemeral");
        assert!(!def.action_values.contains_key("copy-definition"));

        let syn = p
            .inline_query("synonyms ephemeral", SimWallTime(0))
            .expect("synonyms should resolve offline");
        assert!(syn.copy_value.contains("fleeting"));
        assert_eq!(syn.action_values["copy-definition"], def.copy_value);
        assert_eq!(def.action_values["copy-synonyms"], syn.copy_value);
        assert_eq!(syn.item.accessories[0].text, "Synonyms");

        let syn_singular = p
            .inline_query("synonym concise", SimWallTime(0))
            .expect("singular synonym should resolve");
        assert!(syn_singular.copy_value.contains("succinct"));

        let ant = p
            .inline_query("antonym ephemeral", SimWallTime(0))
            .expect("antonym should resolve offline");
        assert!(ant.copy_value.contains("permanent"));
        assert_eq!(ant.item.accessories[0].text, "Antonyms");

        let ants = p
            .inline_query("antonyms fast", SimWallTime(0))
            .expect("antonyms should resolve offline");
        assert!(ants.copy_value.contains("slow"));
    }

    #[test]
    fn rejects_invalid_words_and_never_hijacks_normal_queries() {
        let backend = Arc::new(MockPlatformBackend::default());
        let p = configured(false, backend);

        for invalid in [
            "../etc",
            "foo bar",
            "a",
            "-flag",
            "flag-",
            "a--b",
            "word123",
            "define ../etc",
            "define foo bar",
            "define a",
            "synonym --help",
            "ephemeral",
            "Safari",
            "define ",
        ] {
            assert!(
                p.inline_query(invalid, SimWallTime(0)).is_none(),
                "expected None for {invalid:?}"
            );
        }
        assert!(!is_valid_word("../etc"));
        assert!(!is_valid_word("foo bar"));
        assert!(!is_valid_word("a"));
        assert!(!is_valid_word(&"a".repeat(41)));
        assert!(is_valid_word("well-known"));
        assert!(is_valid_word("ephemeral"));
    }

    #[test]
    fn parses_free_dictionary_api_json_and_formats_detail_markdown() {
        let json = r#"[
            {
                "word": "lucid",
                "phonetics": [{ "text": "/ˈluːsɪd/" }],
                "meanings": [
                    {
                        "partOfSpeech": "adjective",
                        "definitions": [
                            {
                                "definition": "Expressed clearly; easy to understand.",
                                "example": "A lucid account of the incident.",
                                "synonyms": ["clear", "intelligible"],
                                "antonyms": ["confusing"]
                            }
                        ],
                        "synonyms": ["coherent", "clear"],
                        "antonyms": ["obscure"]
                    }
                ]
            }
        ]"#;

        let entry = parse_free_dictionary_json(json.as_bytes()).expect("valid API JSON should parse");
        assert_eq!(entry.word, "lucid");
        assert_eq!(entry.phonetic.as_deref(), Some("/ˈluːsɪd/"));
        assert_eq!(entry.source, "Free Dictionary API");
        assert_eq!(entry.meanings.len(), 1);
        assert_eq!(entry.all_synonyms(), vec!["coherent", "clear", "intelligible"]);
        assert_eq!(entry.all_antonyms(), vec!["obscure", "confusing"]);

        let md = entry.detail_markdown();
        assert!(md.contains("# lucid"));
        assert!(md.contains("*/ˈluːsɪd/*"));
        assert!(md.contains("## *adjective*"));
        assert!(md.contains("Expressed clearly; easy to understand."));
        assert!(md.contains("A lucid account of the incident."));
        assert!(md.contains("### Synonyms\ncoherent, clear, intelligible"));
        assert!(md.contains("### Antonyms\nobscure, confusing"));

        assert!(parse_free_dictionary_json(br#"{"title":"No Definitions Found"}"#).is_none());
        assert!(parse_free_dictionary_json(b"[]").is_none());
    }

    #[test]
    fn search_actions_and_session_lock_enforcement() {
        let backend = Arc::new(MockPlatformBackend::default());
        let p = configured(false, backend.clone());

        let root = p.root_items();
        assert_eq!(root.len(), 1);
        assert!(matches!(
            p.execute(&root[0].stable_key, "search", &BTreeMap::new(), None),
            PluginActionOutcome::PushSearch { placeholder } if placeholder == PLACEHOLDER
        ));

        let rows = p.search("ephemeral", 10, &|| false).unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert!(matches!(
            p.execute(&row.stable_key, "copy-antonyms", &row.payload, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text.contains("permanent")
        ));
        assert!(matches!(
            p.execute(&row.stable_key, "paste-definition", &row.payload, None),
            PluginActionOutcome::PasteToOrigin { text, .. } if text == row.payload["definition"]
        ));
        assert!(matches!(
            p.execute(&row.stable_key, "copy-definition", &row.payload, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text.contains("short time")
        ));
        assert!(matches!(
            p.execute(&row.stable_key, "copy-synonyms", &row.payload, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text.contains("fleeting")
        ));
        assert!(matches!(
            p.execute(&row.stable_key, "detail", &row.payload, None),
            PluginActionOutcome::PushDetail { title, markdown, .. }
                if title == "ephemeral" && markdown.contains("### Antonyms")
        ));

        // Enforce session lock on inline, search, and execute
        *backend.locked.lock().unwrap() = true;
        assert!(p.inline_query("define ephemeral", SimWallTime(0)).is_none());
        assert!(p.search("ephemeral", 10, &|| false).unwrap().is_empty());
        assert!(matches!(
            p.execute(&row.stable_key, "copy-definition", &row.payload, None),
            PluginActionOutcome::Error(msg) if msg == "Session locked"
        ));
    }

    #[test]
    fn audit_linux_dict_only_uses_loopback() {
        let cmd = dict_command(Path::new("/usr/bin/dict"), "word");
        assert!(
            cmd.get_args()
                .collect::<Vec<_>>()
                .windows(2)
                .any(|args| args == ["-h", "127.0.0.1"])
        );
    }

    #[test]
    fn manifest_advertises_online_capability_only_when_opted_in() {
        let backend = Arc::new(MockPlatformBackend::default());
        let offline = configured(false, backend.clone()).manifest();
        assert!(offline.capabilities.network_domains.is_empty());
        assert!(!offline.capabilities.exec_binaries.contains(&"curl".into()));

        let online = configured(true, backend).manifest();
        assert!(
            online
                .capabilities
                .network_domains
                .contains(&"api.dictionaryapi.dev".into())
        );
        assert!(online.capabilities.exec_binaries.contains(&"curl".into()));
    }
}
