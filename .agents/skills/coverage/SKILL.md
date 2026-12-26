---
name: coverage
description: >-
  Use when chasing missed lines/regions to satisfy CI's zero-missed-coverage
  gate, writing tests to close uncovered ranges, or before calling a PR ready
  when it adds branches or deletes tests. Covers the
  coverage-missing.py workflow, coverage-friendly Rust idioms, and the common
  uncovered hotspots.
---

# Coverage Workflow

The CI enforces zero missed lines and zero missed regions. ryl's own code must cover each
region within a single generic instantiation. `crates/ryl-yaml-parser` is generic over its
`Input`, so no one instantiation can reach every region; CI gates it on union coverage
instead (a region counts once any instantiation runs it). `coverage-missing.py` applies
both rules and exits 1 on a gap. CI's PR coverage comment shows exactly what it gates:
ryl's per-instantiation table, then `coverage-missing.py --markdown` (the parser's union
regions and the same gap list, always exiting 0). Use this workflow instead of hunting
through scattered tips:

Deterministic tests own coverage. The helper disables random property cases and saved-seed
replay; add named example tests for uncovered regions instead of relying on property cases.

1. First run `prek run --all-files` and rerun it until all automatic fixes have
   stabilised and a full pass succeeds without modifying files.
2. When CI reports missed coverage, or before calling a PR ready when it adds branches or
   deletes tests (a deleted test can be the only one reaching a branch): run
   `uv run .agents/skills/coverage/coverage-missing.py` (cross-platform; needs `uv`
   and a Rust toolchain with `cargo-llvm-cov`). It reruns the coverage suite and prints
   any uncovered ranges, or explicitly confirms when coverage is complete.
3. If the coverage script itself fails, it prints the failing nextest output (the FAIL
   lines + panic tails); fix those tests, then rerun. Fall back to a manual
   `cargo nextest run` only when you need the full log.
4. If the script reports files, extend CLI/system tests targeting those ranges until
   the script reports `Coverage OK: no uncovered regions.`
5. For richer artifacts (HTML/LCOV), see the cargo-llvm-cov docs (HTML isn't easily
   machine-readable).
6. When coverage points to tricky regions, prefer CLI/system tests in `tests/`
   that drive `env!("CARGO_BIN_EXE_ryl")` so you exercise the same paths as users.
7. When you need to observe the exact flow through an uncovered branch, run the
   failing test under `rust-lldb` (ships with the toolchain). Start with
   `cargo test --no-run` and then
   `rust-lldb target/debug/deps/<test-binary> -- <filter args>` to set breakpoints
   on the problematic lines.
8. If cached coverage lingers, clear `target/llvm-cov-target` and rerun. But **a single
   stubborn uncovered region is usually an unreachable branch, not stale cache** — before
   clearing, confirm the missed line is reachable by *some* input. An unhit `if let`
   else / error arm looks identical to a cache miss but is closed by a test (or an
   `expect`), not a rebuild; chasing the cache first has burned multiple rebuilds.

## Coverage-Friendly Rust Idioms

- Guard invariants with `expect` (or an early `return Err(...)`) when the
  “else” branch is truly unreachable. Leaving a `return` in the unreachable path
  often shows up as a permanent uncovered region even though the condition is
  ruled out. Reserve `assert!` for test-only code or cases where a runtime panic
  is acceptable.
- When walking indices backwards, call `checked_sub(1).expect("…")` instead of
  matching on `checked_sub`; the `expect` documents the invariant and removes
  the uncovered `None` branch that instrumentation reports.
- When collecting spans, store the raw `(start, end)` and filter once at the end rather
  than pushing `Range` conditionally, so LLVM records the conversion branch once.
- Normalize prefix checks with `strip_prefix(...).expect(...)` when the prefix is already
  guaranteed; this removes the otherwise-uncovered `return` path.

Windows/MSVC: ensure the `llvm-tools-preview` component is installed (already listed in
`rust-toolchain.toml`). Run from a Developer Command Prompt if linker tools go missing.

## Common hotspots

- A CLI/system test that sets a subprocess working dir via `Command::current_dir` can stop
  the instrumented child writing its `.profraw` (so its lines read as uncovered). Drive
  coverage-sensitive dedup/path tests with absolute paths instead of changing cwd.
- Configuration discovery: use the `Env` abstraction (`discover_config_with`) and fake
  envs to hit inline data, explicit files (success and YAML failure), and env-var paths.
- Project configuration search: cover empty inputs, single files without parents, and
  multiple files in the same directory to trigger dedup logic.
- YAML parsing: drive `from_yaml_str` through string vs sequence options and ensure rule
  merges hit both update and insert branches.
- CLI context resolution: pass an empty `PathBuf` into `resolve_ctx` to trigger the
  fallback to `.`.
- Flow scanners in rules: keep offsets in bytes using `marker_byte_offset` and `BytePos`
  from `crate::rules::support::span_utils`; derive diagnostic character columns with
  `punctuation::Columns::at`. Integration tests assert public diagnostic
  positions instead of importing the crate-private helper.
- Rules using the shared `crate::rules::support::mapping_key_walker::Walker` to track
  key/value position must advance it for *every* node-producing event, including
  `Event::Alias` (call `Walker::skip_node`). An alias in value position (`k: *a`, or a
  `<<: *base` merge) that does not advance the walker desyncs the key/value alternation,
  so the following key is read as a value and vice-versa. Exercise rules with aliases in
  both key and value position.
- Resolving a scalar to its typed value (int/bool/null/float/string) is centralised in
  `crate::yaml_dom::scalar` (`resolve_scalar` / `resolve_plain_scalar`); reuse it rather
  than reinventing parsing. Unversioned resolution uses YAML 1.2 **core** (leading-zero
  decimal is an int, an empty plain scalar is null, `0x`/`0o` radixes, full bool/null
  spelling sets). Version-sensitive rules honor explicit version directives and retain
  cross-version quoting safeguards.
- Matching a core-schema tag (`!!int`, `!!str`, …): use
  `crate::yaml_dom::core_schema_suffix(tag)` / `is_core_schema(tag)`. They wrap the parser's
  `Tag::suffix_in_namespace`, which resolves every spelling (verbatim, `!!`, a `%TAG`
  split mid-token), and unlike the parser's strict `Tag::is_yaml_core_schema` they also
  accept non-core types such as `merge`.
