---
name: property-tests
description: >-
  Use when adding or changing a rule's detection or safe-fix behaviour, or
  editing any property-test suite (safe-fix / fix-convergence / formatter guarantee /
  rule-checker / markdown-fix / config), or adding a formatter pass. Covers what
  each generator must be extended with, the under-10-minute pre-commit run, the real-world
  corpus tools, and which rules intentionally have no safe `--fix`.
---

# Property Tests

When implementing a new rule or changing an existing one, extend the relevant
property-test generator(s) so the new/updated syntax is actually exercised (each suite
below lists exactly what to extend and the deterministic guard to add), then
before committing run every suite at its default count. A **newly added `proptest!`
function** also gets one 20× run on its own; new cases from an extended generator do not
count. Multiply that function's own case count: 5120 for a default 256-case test, 10240
for one pinned at 512, e.g.:

```sh
PROPTEST_CASES=10240 cargo test --release --test integration property_check::<test_name> -- --exact
```

`--exact` stops substring matching. Existing suites never run at 20×.
Local suites use proptest's default 256
cases unless they pin `cases` themselves; `PROPTEST_CASES` still overrides a pinned
`cases`. Keep the whole step **under 10 minutes**. Commit only once it is green.
Seeds stay in gitignored
`target/proptest-regressions/` beneath each package; never commit seed files.

**An integration branch's tip runs every suite at its default count**, not only the
touched ones; a release runs the soak below. Any failure a property run finds, in any
branch, gets the fix plus a named deterministic regression test that reproduces it
without proptest, in the branch where it was found. A seed regenerates input through
the current generator, so a seed cannot preserve a concrete regression.

## Coverage and CI

Deterministic tests own coverage: give every region a named example test, even when a
property case already reaches the region. Coverage runs with `PROPTEST_CASES=0` and
`PROPTEST_DISABLE_FAILURE_PERSISTENCE=1`, so neither random cases nor saved seeds can
satisfy the gate. Proptest replays local seeds before generating random cases;
`PROPTEST_CASES=0` with persistence enabled runs only saved cases.
Local property runs and the integration gate keep their default counts.

## Soak

`uv run --script scripts/property_soak.py --minutes N [--cases M]` builds the test
binaries, then runs each `property_` suite round-robin, `M` cases per run (default 256)
with fresh seeds, until `N` minutes pass. It stops at the first failure, keeping the seed
and printing the regression files' paths and contents, and exits 1. The per-suite table
of runs, cases and cases per second shows a suite that got slower. `property-soak.yml` runs
it nightly for 60 minutes and uploads the seed on failure; a release runs it last before
the timing gates (release skill).

A failed nightly soak opens an issue titled `Property soak failure: <suite>`, or
comments on the open one; an open issue is one not yet triaged. To
triage, download the `proptest-regressions` artifact, check out the soak's
SHA, and restore each seed file under the corresponding package's
`target/proptest-regressions/`. Run the failing suite at that SHA with
`PROPTEST_CASES=0` and persistence enabled. Extract the concrete failing input and land
a named deterministic regression test; never commit the seed. Replaying against a later
generator can silently exercise a different input.

The shared `failure_persistence!` macro in `tests/property.rs` anchors paths at
`CARGO_MANIFEST_DIR`; the parser crate uses the same package-root convention. Proptest
creates missing parent directories when saving a failure.

## Property Tests For Safe Fixes

`tests/property_safe_fix.rs` runs generated YAML through `apply_safe_fixes` and asserts
three *soundness* invariants (a safe fix must never change meaning, but need not be
complete — so it does *not* assert "no diagnostics remain"): idempotence, parse
preservation (parses to an equal `YamlOwned`), and a leading `# ryl disable` making the
fix a byte-for-byte no-op. It runs a matrix of named configs — eight YAML
(`yamllint-default`, `best-practice`, `strict-single`, `strict-double`, `consistent`,
`truthy-title-case`, and `spacing-zero`/`spacing-disabled` for the `colons`/`hyphens`
tolerances 0 and -1) plus three TOML-backed (`best-practice-toml`, covering ryl-only
options like `allow-double-quotes-for-escaping`, and two `comments` spacing variants
exercising `max-spaces-from-content`). The generator's block entries vary the spacing
around `:` (including a tab and explicit `?` keys, whose value may be a compact
collection on the `:` line), and `Node::BlockSeq` emits block sequences: varied dash
spacing, block and multi-line scalars, `- !!map`, `- &m` and bare `-` bodies, and
compact `- k: v` / `- - a` items, multi-line ones included. Each entry's `Layout` varies
the indentation it nests at (width 1–5, sequences flush with their key) and its leading
comment's column; block scalars take indicators 1–4, whitespace-only lines and a comment
after the body; plain, quoted and flow continuations sit at random depths past their
parent. Flow nesting usually reaches depth 2, with rare depth-8 trees, long quoted
lines and long blank tails. Deterministic siblings pin
known-dirty / production-bug inputs through the same checks (and assert the fixer clears
them) so the property can't pass vacuously.

When you add a new `FixSafety::Safe` rule:

1. Add its rule id to `SAFE_FIX_RULES` and to `COMMON_SAFE_FIX_RULES_YAML` in
   `tests/property_safe_fix/config.rs`, and its `fix` to `pipeline_rules` in
   `tests/property_fix_convergence.rs`. If the new rule introduces meaningful config
   axes, add a variant to `QUOTED_STRINGS_VARIANTS` (or a peer constant for that
   rule) so the matrix exercises each regime; ryl-only options must go through
   the TOML slot rather than YAML.
2. Extend the AST / renderer in that file so generated documents exercise the
   syntax the new fixer targets. Skipping this leaves the property tests green
   for the wrong reason — the fixer has nothing to do.
3. Run `cargo test --test integration property_safe_fix::` and resolve any failures before
   landing the rule.
4. Add a focused CLI-level regression test in `tests/cli_fix.rs` (or the
   rule-specific file) for any production bug discovered along the way, so the
   property suite is backed by a deterministic guard.

`parse_for_compare` sorts every mapping's entries before comparing, because
`key-ordering` reorders them; anything else that loads YAML to compare a fix's
output (`property_markdown_fix`) goes through it.

Failing inputs persist locally at `target/proptest-regressions/property_safe_fix.txt`
and replay first on every run.

## Property Tests For Unsafe Fixes

`tests/property_unsafe_fix.rs` draws scalars `truthy`, `octal-values` and
`schema-dependent-values` flag in an undeclared document under target 1.1, spells each
one's expected fix per `source-version` independently of the fixer, and asserts the
`apply_safe_fixes` output byte-for-byte across source version, `unsafe-fixes` on/off and
`quoted-strings` single quotes, plus idempotence and the hint flags. A new unsafe fix
extends its generator and `fix::UNSAFE_FIX_RULE_IDS`.

## Property Tests For `key-ordering`'s Fix

`tests/property_key_ordering_fix.rs` has its own generator of nested and
sequence-item mappings carrying every shape the fix declines (loose comments,
anchors and aliases, `true`/`True`, keep-chomping scalars, tags, `?` keys, flow
mappings, directives). Beyond idempotence and loaded-data preservation it asserts
that every line survives, that leading and trailing comments keep their anchor
line, and that the verification backstop in `key_ordering::fix` never fires:
whatever stays out of order is named by `key_ordering::unfixed` with a bail
reason. It runs under `orders` configs too (loaded from a file, since `orders` compiles
only then), so a path-selection change is covered by the same invariants. Extend that
generator, not the shared one, when adding a bail condition.

## Property Tests For `sequence-ordering`'s Fix

This is the one fix that changes loaded data, so the shared suites keep it off (no
`orders`) and stay strict. `tests/property_sequence_ordering_fix.rs` renders a document
model, sorts the model by plain string comparison and requires that exact text. An array
the fix must decline is fixed text in `DECLINED`, paired with its reason. Add a new entry
shape to `VALUES` and a new refusal to `DECLINED`. A second property puts spaces or tabs
on every blank line and before leading and trailing comments, and compares the scalar
values the reference parser reads, since ryl's parser reads such lines beside a block
scalar differently. The `key-ordering`
suite makes the same comparison.

## Property Tests For Fix Convergence

`tests/property_fix_convergence.rs` asserts the `--fix` pipeline converges: each
rule's `fix` reaches a fixed point within `RULE_FIX_MAX_ITERATIONS` (so the cap in
`src/fix.rs` never silently truncates a fixer), the whole pipeline settles within
`FIX_PIPELINE_MAX_PASSES` without revisiting an earlier state (two fixers undoing each
other), and one `apply_safe_fixes` call leaves nothing for a second to change. It
rebuilds a pipeline pass from each rule's public `fix` in `pipeline_rules`, repeats it to
a fixed point, and asserts that probe matches `apply_safe_fixes` byte-for-byte. Its generator
(`property_fix_convergence/stack.rs`) wraps `arb_document` entries in indented
comments, whitespace-only blanks, trailing spaces and `---`/`...` markers so fixers
act on the same lines.

When you add a new `FixSafety::Safe` rule, add it to `pipeline_rules` at its position
in `fix::SAFE_FIX_RULE_IDS`; `probe_covers_every_safe_fix_rule` fails until you do,
and the byte-for-byte assertion fails on a misordering that changes the output.
Failing inputs persist locally to
`target/proptest-regressions/property_fix_convergence.txt`; run with
`cargo test --test integration property_fix_convergence::`.

## Property Tests For The Formatter Guarantee

`tests/property_format.rs` proves the formatter's guarantee for every row of the pass
table in `property_format/passes.rs`: idempotence, parse preservation,
value preservation, and comment/anchor fidelity. The `format/*` rows run
`ryl::format::format_str`: `format/default` (an empty `[format]` table),
`format/quote-double`, and `format/non-defaults` (every non-default `[format]` value). The
`fix/*` rows prove `ryl check --fix` on the same rules: `apply_safe_fixes` under a config
enabling the format-owned rules (`FORMAT_OWNED_RULES`, pinned equal to
`format::FORMAT_RULE_IDS`; `line-length` and `indentation` have no safe fix; `truthy`
and `key-ordering` are lint-owned and stay out), one per quoted-strings variant plus a
TOML row for the ryl-only ladder options.

- Value preservation compares the parser's event stream (`property_format/representation.rs`),
  correcting block-scalar values where the parser differs from the reference parser; the
  terminal and blank-only reference fixtures pin those corrections. It retains document
  count, node kinds, entry order, duplicate keys, explicit
  tags, the anchor/alias graph, and each scalar resolved against its document's declared
  version. A `%YAML 1.1` document resolves plain scalars through the suite's own 1.1
  table, written independently of `quoted-strings`'.
- `check_values` also compares the YAML 1.2 reference parser's events
  (`property_format/reference.rs`) whenever the output differs, ignoring only document
  markers, flow indicators, scalar style and anchor names. It skips an input the
  reference rejects (a lenient repair) and fails an output it rejects. One persistent
  Node process per test thread runs the `tests/yaml-reference-parser` submodule (npm-free
  through `node_shims/`, with an astral-character lookbehind fix in `reference.cjs`).
- Whitespace-tail breadth lives in `arb_whitespace_block_scalar`, shared by YAML and
  Markdown properties and direct re-indentation, including tails without a final line
  break. Keep named regressions for the CRLF seed and multiple whitespace content lines
  instead of fixture matrices.
- Comment fidelity keys each trimmed comment to the data events before it and whether it
  is inline; anchor and alias names must survive in order.
- Re-indent (`reindent_places_each_line_or_leaves_its_document`) calls
  `indentation::reindent` at widths 1–4: each line keeps its trimmed text and the line
  count holds, a refused document is byte-identical, and `indentation::check` passes on
  every line outside a refused document.
- The generator (`property_format/properties.rs`) adds anchors, aliases, tags,
  escape-bearing quoted scalars and quoted block-mapping keys to the fix-convergence
  stacked documents. `arb_flow_pairs` covers single pairs in flow collections, with and
  without `?`, a key or a value, under every `arb_format_config` setting.

A new formatter pass, or a rule graduating to the formatter, adds its row to the pass table
before it ships; widen the generator if it rewrites syntax the stacked documents lack.
`a_deliberately_broken_pass_fails_the_suite` feeds broken passes through the same checks,
and `representation_tells_apart_what_value_preservation_forbids` pins the oracle's
resolution; extend both when an invariant changes. Failing inputs persist to
`target/proptest-regressions/property_format.txt`; run with
`cargo test --test integration property_format::`.

### Formatter confluence

`tests/property_format_confluence.rs` checks
`format(scramble(input)) == format(input)` on independently rendered nested fixtures.
Each format rule has a presentation perturbation; the registry test compares the
scramblers with `FORMAT_RULE_IDS`. Deterministic witnesses require every scrambler to
change source bytes and converge. Random cases combine perturbations and formatter
targets, checking reference events, resolved values, comments and anchor names first.
The strict reference comparison rejects invalid inputs rather than treating them as
lenient repairs.

Confluence applies only to presentation the selected targets normalize. Marker targets
add, blank lines are removed, comment spacing is normalized, and quote/line-ending
targets are explicit. The folding perturbation splits quoted prose, which the quote
stage collapses; existing plain-scalar line breaks are intentionally retained. Existing
preservation and idempotence suites still exercise preserve and auto settings.

When adding a format rule, add a scrambler and a deterministic witness. Run
`cargo test --test integration property_format_confluence::`; the new property gets
the usual 20× run.

### Corpus tools (optional)

The full corpus runs take hours, so they are diagnostics, never a PR or release gate;
`--fixtures-only` parity is the routine check. Full parity:
`uv run --script scripts/formatter_output_parity.py <baseline-ryl> <candidate-ryl>`.
Build both binaries before the run. The script restores each pinned corpus file from its
original bytes before both binaries, then compares output bytes, exit status, stdout
and stderr. It covers the corpus's default/fold modes, formatter configuration profiles
and named edge cases, including Markdown hosts. Use repeated `--repo` and `--profile`
options to split a long run into bounded batches; `--markdown-only` runs just the pinned
Markdown repos. A full run covers every repo and profile across the batches. Run
`uv run scripts/formatter_corpus_check.py run` independently for preservation and
idempotence.
Set `RYL_CORPUS_BINARY` to pin an immutable candidate; the Rust oracle build can
replace `target/release/ryl` during the run.
The checker disables ryl's result cache so the second format actually checks idempotence.

`uv run scripts/formatter_corpus_check.py run` formats the pinned repos in
`scripts/formatter_corpus.toml` with the release build, in the default and
`fold-long-lines = true` modes, and exits 1 on a hard failure: a value, comment or anchor
change (the ignored `corpus_pairs_keep_the_guarantee` test, which applies the same
oracle, plus py-yaml12), a non-idempotent file, or a panic. Add `--repo owner/name` to run
one repo. `--proptest-cases <n>` also runs every property suite at `n` cases, one after
another. `rust-known-errors` and
`yaml12-known-errors` in the manifest list files an oracle's own parser misreads;
When py-yaml12 disagrees and both streams end in block scalars with identical bytes
before the final scalar, PyYAML's scanner marks the py-yaml12 verdict unavailable;
the Rust oracle still judges the pair. An
entry waives that oracle's value verdict only while the original and formatted bytes
match its `before-sha256` and `after-sha256`, and one the run no longer hits fails the
run as stale. Any ryl error, panic or timeout fails the run too.
`uv run scripts/formatter_corpus_check.py refresh` moves every pin to the head of its
`branch`, else the default branch (`refresh = false` holds one; `--repo` limits it;
`--dry-run` only reports; a full run sets `tested-date`), and lists each known-error
waiver whose file changed at the new commit, so the waiver would stop applying.
`uv run --with pytest --with typer --with py-yaml12 --with pyyaml --with platformdirs
pytest tests/test_formatter_corpus_check.py tests/test_formatter_output_parity.py` tests
both corpus scripts. Minimise a failing
file by deleting lines while it still fails, then land it as a deterministic test that
runs `check_invariants` over every pass-table row, and widen the generator if it could
not have produced the shape.

## Property Tests For Rule Checkers

`tests/property_check.rs` property-tests the **detection** path: it runs every rule's
`check()` over generated YAML and asserts oracle-free invariants — `check()` never
panics, every span is in-bounds and **character-aligned** (`1 <= line <= line_count`,
`1 <= column <= chars_on_line + 1`), a leading `# ryl disable` mutes every rule (only a
syntax error survives), and block-disabling a firing rule removes its diagnostics. It
targets ryl's fragile byte↔char offset arithmetic rather than semantic correctness.
`property_check/strategy.rs` generates documents biased to trigger every rule (truthy
words, octal/float scalars, duplicate/unordered keys, flow spacing, anchors, long lines,
odd indentation, trailing spaces, `%YAML` version directives) interleaved with multibyte
chars, raw NEL/LS/PS, and mixed LF/CRLF/bare-CR (a bare `\r` is a YAML 1.2 line break
everywhere, so the oracle `line_char_lengths` is CR-aware too). `harness.rs` holds the
trigger-all config and the per-rule dispatch, which calls each `check()` directly (not
`lint_str`, which drops rule spans at and below a parse error) so spans are
bounds-checked even on input that fails to parse.

When you add a new rule, extend `collect_spans` in `harness.rs` to call its
`check()` and add a `(rule-id, triggering-input)` row to `RULE_TRIGGERS` in
`property_check.rs`. The deterministic `each_rule_triggers_and_reports_in_bounds_spans`
test asserts each rule fires on its crafted input, so the property assertions
cannot silently pass vacuously if the generator drifts. Failing inputs persist
locally to `target/proptest-regressions/property_check.txt`. Run with
`cargo test --test integration property_check::`.

## Property Tests For Markdown `--fix`

`tests/property_markdown_fix.rs` property-tests `fix::fix_markdown_str` (write-back into
embedded YAML). It reuses the safe-fix generator via `#[path]` and wraps the documents
into a Markdown host (`property_markdown_fix/wrap.rs`), asserting four oracle-free
invariants across the config matrix: host bytes outside regions stay byte-identical
(region count/kinds stable), each region's parsed value is preserved, each region is
untouched or rewritten to exactly its `apply_safe_fixes_filtered` form, and it's
idempotent. Deterministic siblings pin known-dirty / CRLF / ragged /
fence-crossing-front-matter cases.

Extend this suite only when the Markdown extractor/wrapper grows new region shapes:
add a `wrap.rs` variant and a deterministic sibling. A failure creates
`target/proptest-regressions/property_markdown_fix.txt`; run
`cargo test --test integration property_markdown_fix::`.

## Property Tests For Markdown Formatting

`tests/property_markdown_format.rs` exercises the same Markdown write-back with
`Rewrite::Format` under every `format/*` profile from `property_format/passes.rs`
plus a random profile from `property_format/settings.rs` per case.
The shared Markdown wrapper embeds the formatter's decorated YAML generator; each region
must preserve its core and YAML 1.1 representation, comments and anchor names, while
host bytes stay identical and formatting is idempotent. Deterministic dirty-region and
oracle-mutation tests prevent vacuous passes. A failure creates
`target/proptest-regressions/property_markdown_format.txt`; run
`cargo test --test integration property_markdown_format::`.

## Property Tests For Config Parsing

`tests/property_config.rs` property-tests **configuration robustness**:
`property_config/strategy.rs` generates randomized configs (random rule subsets, levels,
and options, mixing valid with hostile values — invalid regexes, ill-typed/out-of-range
scalars, bogus locales) rendered to both YAML and TOML. The oracle-free invariant: the
pipeline errors or succeeds but **never panics** — YAML via `YamlLintConfig::from_yaml_str`
(then linting samples, to drive the `.expect()`s in `key-ordering`/`quoted-strings`
`resolve()`), TOML via `parse_toml_config_str -> validate_toml_config ->
normalize_toml_config`, then loaded from a file so `finalize` compiles path-based
settings such as `key-ordering` `orders`. Deterministic siblings pin empty-config, invalid-regex,
billion-laughs, and rich-valid cases. When a rule gains a config-compiled regex or typed
option, add its key(s) to `CATALOG` in `strategy.rs`.

## Property Tests For Schema Validation

`tests/property_schema.rs` compares JSON-compatible projection with the shared YAML
DOM generator and checks diagnostic spans with the rule-checker generator. Separate
properties exercise versioned merges, scalar tags, alternative-schema failures and
schema-header selection across lint fixes and formatting. Extend the relevant generator
when changing projection or directive handling, and retain a named deterministic witness.
Run `cargo test --test integration property_schema::`; failures persist in
`target/proptest-regressions/property_schema.txt`.

## Scaling Check

`uv run --no-project scripts/scaling_check.py` times the release binary on growing
inputs (0.5-8 MiB and 100-10,000 files) and flags any series whose log-log slope
of time against size exceeds 1.2. It covers each rule alone on input dense with its
violations, each rule option at a non-default value, and `check`, `check --fix`,
`format` and `format --markdown` on clean, unformatted and structural stress inputs.
A full run takes about 30 minutes; `--only <substring>` reruns one series. The
`release-gates` job in `benchmark.yml` runs it before a release; run it yourself after
changing a per-token or per-region loop. Most superlinear paths found so far were a
whole-line or whole-document rescan repeated per violation or per region.

## Rules Without A Safe `--fix`

These rules are intentionally not part of `SAFE_FIX_RULES`. Each entry is the
one-sentence reason `--fix` cannot rewrite the rule without risking changed
parsed values or unintended user-visible behaviour. Revisit this list when
considering a partial safe fix — if you can satisfy the property-test
invariants for some subset, move the rule into `SAFE_FIX_RULES` and document
the unsafe-trigger subset in that rule's module-level doc comment instead.

- `anchors` — Fixing requires choosing which anchor an undeclared alias
  should point at, which duplicate to keep, or whether an "unused" anchor is
  actually referenced from a template the linter cannot see.
- `block-scalar-chomping` — YAML has no explicit *clip* indicator (only `-`
  strip and `+` keep exist), so a bare `|`/`>` cannot be annotated without
  switching it to strip or keep, which changes the scalar's trailing newlines
  and resolved value; the choice is the author's intent.
- `empty-values` — The rule's intent is to force the user to choose between
  `~`, `null`, or restructuring; auto-inserting a literal contradicts the
  rule's purpose and would silently change downstream behaviour.
- `float-values` — Rewrites such as `0.5 → .5`, `.5 → 0.5`, expanding
  `1e3 → 1000`, or replacing `.nan`/`.inf` all change the scalar's string
  representation and, in tagged or string-typed consumers, its semantic value.
- `indentation` — Re-indenting alters the block-structure boundaries the
  YAML grammar uses to delimit mappings, sequences, and scalars; any
  non-trivial fix risks changing the parsed value. `ryl format` re-indents
  instead, refusing a document whose events would change (#383).
- `key-duplicates` — Resolving a duplicate requires deciding which key (and
  value) to keep; both choices alter the parsed mapping and need user intent.
- `line-length` — Splitting an over-long line requires line-folding decisions
  that depend on whether the scalar is plain, quoted, or block-styled, and on
  whether folding is semantically allowed; no single rewrite is universally
  safe.
- `merge-keys` — Removing a `<<` merge requires inlining the merged mapping's
  resolved keys/values (which the source text alone does not carry) and would
  change the document's structure; quoting the `<<` silently drops the merge, so
  no rewrite is universally safe.
- `octal-values` — Resolving `010` requires knowing whether the user meant
  the integer `8`, the integer `10`, or the string `"010"`; the YAML source
  alone cannot disambiguate. Its unsafe fix takes the answer from `source-version`.
- `schema-dependent-values` — Same as `octal-values`: `22:22` is a string or 1342
  depending on the reader, so only the unsafe fix, steered by `source-version`, rewrites
  it.
- `tags` — Rewriting or removing a flagged tag changes the node's resolved
  type (`!!omap` to a plain mapping, `!env` to a string, …) or requires
  guessing the intended value, so no rewrite is universally safe.
- `unicode-line-breaks` — The `\N`/`\L`/`\P` escape is valid only inside a
  double-quoted scalar; rewriting a raw NEL/LS/PS in a plain or single-quoted
  scalar, a comment, or a block scalar would require changing the quoting style
  or guessing intent, so no rewrite is universally safe.
