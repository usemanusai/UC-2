# Fuzz targets

Four parsers take text an operator or a page controls, and each has a libFuzzer
target built on the same harness the test suite uses:

| Target | Entry point |
|---|---|
| `css_selector` | `uc_core::discovery::validate_css_selector`, `uc_kernel::heuristics::validate_selector` |
| `config_converter` | `uc_converters::parse_any` for native/LoliScript/SilverBullet, `ConfigFormat::parse`, and `from_opk_bytes` |
| `discovery_schema` | `uc_core::discovery::parse_result` and the `DiscoveryResult` round trip |
| `html_extraction` | `uc_browser::locators::html_to_dom_node` plus the tree walks in `uc_math::tda` |

The bodies live in `crates/uc-fuzz`, which is a normal workspace member, so
`cargo test --workspace` runs the same entry points against a deterministically
mutated corpus on every push. That test is the always-on half; libFuzzer is the
part you run when you change a parser.

## Running

libFuzzer needs a nightly toolchain and `cargo-fuzz`:

```bash
rustup toolchain install nightly
cargo install cargo-fuzz
cd rust
cargo +nightly fuzz run html_extraction -- -max_total_time=300
```

Targets accept the usual libFuzzer flags. To keep a finding, copy the crashing
input into the matching `corpus/` directory:

```
rust/fuzz/corpus/html_extraction/   # seed inputs, in the repo
rust/fuzz/artifacts/html_extraction/ # crashes, git-ignored
```

`corpus/` starts empty: the seeds embedded in `crates/uc-fuzz/src/lib.rs` are
what both consumers start from, and libFuzzer adds to the directory as it
explores. A crash worth fixing becomes a regression test in `tests/corpus.rs`
before it becomes a corpus file.

## Depth cap

`html_to_dom_node` stops nesting at `MAX_DOM_DEPTH` (512), matching Blink, which
is also what keeps the recursive tree walks and `Drop` from overflowing the
stack on a hostile document. `deeply_nested_html_does_not_overflow_the_stack`
holds that line.
