//! Seeded corpora and a mutation harness for the four parsers that consume
//! untrusted text: the CSS-selector validators, the configuration converter,
//! the discovery schema, and the HTML→DOM builder.
//!
//! The same entry points serve two consumers:
//!
//! * `rust/fuzz/fuzz_targets/*.rs` drive them with libFuzzer, which needs a
//!   nightly toolchain and is run on demand (`cargo +nightly fuzz run …`).
//! * `tests/corpus.rs` drives them from a fixed PRNG seed on stable Rust, so
//!   `cargo test --workspace` proves on every run that a few thousand mutated
//!   inputs still do not panic.
//!
//! A panic here is the finding: each exercise function does the work the engine
//! does with the input and discards the result, so a crash is a crash in
//! production too.

use serde_json::Value;

/// A small deterministic PRNG (xorshift64), so a corpus run is reproducible.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        (self.next_u64() % bound as u64) as usize
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// Bytes that steer parsers into their awkward branches: tag delimiters, quotes,
/// escapes, JSON punctuation, and the start of a UTF-8 sequence.
const INTERESTING: &[u8] = b"<>/\"'{}[]:,;#\\=&?%+*()!|-\n\r\t\0\x7f\xc3\xa9\xf0";

/// Apply up to eight random edits drawn from the caller's corpus.
///
/// Edits are made on `char` boundaries so a mutated multi-byte character cannot
/// panic the harness itself.
pub fn mutate(seed: &str, corpus: &[&str], rng: &mut Rng) -> String {
    let mut current: Vec<char> = seed.chars().collect();
    let edits = 1 + rng.below(8);
    for _ in 0..edits {
        match rng.below(6) {
            0 if !current.is_empty() => {
                let at = rng.below(current.len());
                current[at] = *rng.pick(INTERESTING) as char;
            }
            1 => {
                let at = rng.below(current.len() + 1);
                let filler = *rng.pick(INTERESTING) as char;
                current.insert(at, filler);
            }
            2 if !current.is_empty() => {
                let at = rng.below(current.len());
                current.remove(at);
            }
            3 if !current.is_empty() => {
                let start = rng.below(current.len());
                let end = start + rng.below(current.len() - start) + 1;
                let slice: Vec<char> = current[start..end].to_vec();
                let at = rng.below(current.len() + 1);
                for (offset, character) in slice.into_iter().enumerate() {
                    current.insert(at + offset, character);
                }
            }
            4 => {
                let other: Vec<char> = rng.pick(corpus).chars().collect();
                let take = rng.below(other.len() + 1);
                let at = rng.below(current.len() + 1);
                for (offset, character) in other[..take].iter().enumerate() {
                    current.insert(at + offset, *character);
                }
            }
            _ => {
                let at = rng.below(current.len() + 1);
                let run = rng.below(4) + 1;
                for offset in 0..run {
                    let filler = *rng.pick(INTERESTING) as char;
                    current.insert(at + offset, filler);
                }
            }
        }
    }
    current.truncate(MAX_MUTATED_CHARS);
    current.into_iter().collect()
}

/// Longest mutated input the harness produces.
///
/// The parsers are linear in their input, so an unbounded corpus grows the run
/// time without reaching new code; a real configuration or fragment is far
/// under this.
pub const MAX_MUTATED_CHARS: usize = 8192;

/// Selector strings that are valid, invalid, or near-miss.
pub const SELECTOR_SEEDS: &[&str] = &[
    "#email",
    "input[name=\"password\"]",
    "form > div:nth-child(2) input",
    "a[href^=\"https://\"]",
    ".login-form .submit",
    "button:has-text(\"Sign in\")",
    "*",
    "div::before",
    "[data-testid='login']",
    "svg|path",
];

/// Discovery-schema documents: complete, partial, and malformed.
pub const DISCOVERY_SEEDS: &[&str] = &[
    r##"{"email_selector":"#email","password_selector":"#pass","submit_selector":"#go"}"##,
    r#"{"website_link":"https://app.test/login","email_selector":"input[type=email]"}"#,
    r#"{"email_selector":"definitely the email box","next_selector":"a[href*=next]"}"#,
    r#"{"result_url":"https://app.test/account","captcha_selector":".g-recaptcha"}"#,
    r#"{}"#,
    r##"{"email_selector":"#email","email_selector":"#other"}"##,
    r#"{"valid_url":"https://app.test/home","twofa_selector":"input[type=tel]"}"#,
];

/// Configuration documents: native `key=value`, LoliScript, and SilverBullet.
pub const CONFIG_SEEDS: &[&str] = &[
    "EMAIL=user@example.com\nPASSWORD=hunter2\nWEBSITE=https://app.test/login\n",
    "email = %email%\npassword = %password%\nsubmit = #go\n",
    "LOG IN\nfunction Login(user, pass)\nBLOCK:HttpRequest\n  url = \"https://app.test/login\"\nENDBLOCK\n",
    "using System.Text;\nBLOCK:KeyCheck\n  KEYCHECK\n    KEY \"SUCCESS\"\nENDBLOCK\n",
    "capture = #token\ncapture_type = text\nnext = a[href*=next]\n",
    "",
];

/// HTML fragments, including the malformed shapes a browser has to survive.
pub const HTML_SEEDS: &[&str] = &[
    "<div id=a><span>hello</span><button>x</button></div>",
    "<form><input name=email><input type=password><button>Sign in</button></form>",
    "<div><div><div><p>deep</p></div></div></div>",
    "<a href=\"https://app.test\">link</a>",
    "<ul><li>one<li>two<li>three</ul>",
    "<div class=login-form><script>var x = '<div>';</script></div>",
    "<",
    "</div></div>",
    "<!-- comment --><p>text",
];

/// Exercise the selector validators the discovery bridge and the finder use.
pub fn exercise_selector(input: &str) {
    let _ = uc_core::discovery::validate_css_selector(Some(input));
    let _ = uc_core::discovery::validate_css_selector(None);
    let _ = uc_kernel::heuristics::validate_selector(input);
}

/// Exercise the configuration converter across every text format it accepts.
pub fn exercise_config(input: &str) {
    let _ = uc_converters::parse::parse_any(input, uc_converters::ConfigFormat::Native);
    let _ = uc_converters::parse::parse_any(input, uc_converters::ConfigFormat::Loli);
    let _ = uc_converters::parse::parse_any(input, uc_converters::ConfigFormat::Svb);
    let _ = uc_converters::ConfigFormat::parse(input);
    let _ = uc_converters::from_opk_bytes(input.as_bytes());
}

/// Exercise the discovery schema: JSON decoding, field validation, and the
/// export the bridge hands back to the caller.
pub fn exercise_discovery(input: &str) {
    if let Ok(value) = serde_json::from_str::<Value>(input) {
        if let Ok(result) = uc_core::discovery::parse_result(value) {
            let _ = result.missing_fields();
            let _ = result.to_gui_dict();
        }
    }
    if let Ok(result) = serde_json::from_str::<uc_core::discovery::DiscoveryResult>(input) {
        let _ = result.missing_fields();
        let _ = result.to_gui_dict();
    }
}

/// Exercise the HTML→DOM builder and the tree walks that run on its output.
pub fn exercise_html(input: &str) {
    let node = uc_browser::locators::html_to_dom_node(input);
    let _ = node.count_nodes();
    let _ = uc_math::tda::calculate_subtree_simhash(&node);
    let _ = uc_math::tda::prune_dom_tree(&node);
    let _ = uc_math::tda::zss_tree_edit_distance(&node, &node);
    drop(node);
}
