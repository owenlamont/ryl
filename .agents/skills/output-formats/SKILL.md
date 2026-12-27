---
name: output-formats
description: >-
  Use when changing `--output-format`/`--output-file`, the `[output]` TOML table, or
  the JUnit/GitLab report writers. Covers the repeatable-target model, the
  CLI > config > default precedence, every exit-2 guard on conflicting
  destinations, and the GitLab fingerprint contract.
---

# Output Formats

User docs: `docs/output-formats.md`.

## Formats and default streams

For `check`, select with `--output-format`/`-f` (`--format` is a visible yamllint alias).
The streaming console formats
`standard`/`colored`/`github`/`parsable` default to **stderr**; the whole-document
report formats `junit` (JUnit XML via `quick-xml`) and `gitlab` (GitLab Code Quality
JSON via `serde_json`) default to **stdout**. `auto` never selects junit/gitlab.

GitHub output emits the unsafe-fix hint as `::notice::` and the deprecated directive
summary as `::warning::`, both on stderr. The summary has no location; it counts
affected files. Both messages use `github_escape` for workflow-command data.

## Multiple outputs per run

The RuboCop/Biome model: `--output-format` is repeatable and each `-o/--output-file`
binds to the most recent `--output-format` (`resolve_cli_targets` recovers CLI order via
`ArgMatches::indices_of`, so `main` uses `Cli::command().get_matches()` +
`from_arg_matches`); `-o -` is stdout, a path is a file, none is the format's default
stream. Console + a report file in one run is therefore supported (closes #285's original
ask), e.g. `-f auto -f gitlab -o gl.json`.

## The `[output]` table

An `[output]` **TOML table** (ryl-only, TOML-only — `config_schema::OutputTable`/
`OutputDestination`, rejected in YAML config) configures the same per-format destinations
(`[output.gitlab] path=…`; absent `path` = default stream, `"-"` = stdout). A file path
resolves against cwd but must stay inside the config's folder (`payload-hardening` skill).

Precedence **CLI > config > default**: `resolve_targets` returns the CLI pairs if any
`--output-format` was given, else `config_targets` of the run config's
`[output]`, else one default auto-console target. The `[output]` is read run-level
alongside `lint.strict` by `run_config_settings` (the `-c`/`-d`/env global config,
else the inputs-anchored project
config so `ryl check .` honors a project `.ryl.toml`; a malformed config is propagated —
the empty-input case has no per-file discovery to surface it, so an invalid `[output]`
still errors). `--diff` skips config `[output]` (it has its own unified-diff output), so
only an explicit CLI `--output-format junit|gitlab` conflicts with it.

## `ryl format --check`

`FormatArgs::output_format` is a single `Option`, with no `-f`, `--format` or `-o`, as
in ruff. `format_targets` uses it only under `--check`, overriding `[output]`; `--diff`
keeps the default console target.

## Pipeline

`LintSummary::record` does the shared filter+tally once per file into a format-agnostic
`FileRecord{path,kept,error,diff}`, and `RecordStream::push` renders it to every target
as it arrives (`console_block` + an `append_*` fn for console formats). A `GitLab` array
streams too: `GitlabState` carries fingerprint salts across entries only for a path
prefix several entries share, since a salt key starts with its path. JUnit's root counts
precede its body, so `JunitReport` holds the rendered body until `RecordStream::finish`
writes the root. Each target's destination is truncated once, when the stream starts.

A file is opened create+write **without** truncate, then truncated when its stream
starts, so an *existing* artifact survives a later target failing to open; a
*freshly*-created destination may be left empty on a rejected run — cleaning it by path
would race a concurrent writer, so it is left for the failed run, gate CI artifact use on
the exit code. An error that aborts a started run leaves a report of the files before it,
still a complete document: `RecordStream`'s `Drop` closes each report. `open_targets`
opens all destinations before `--fix` mutates (unopenable `-o` fails
fast). An empty/all-ignored input set still emits a valid empty report per target
(a `RecordStream` with no records → `[]` / `<testsuites ...>`).

## Guards (each exit 2)

- `resolve_cli_targets` rejects an unpaired `-o` and a second `-o` on one
  `--output-format`.
- `validate_targets` rejects `--diff` with a report format, and two outputs on one stream
  (`reject_duplicate_streams`, ≤1 stdout / ≤1 stderr).
- `open_targets` rejects two outputs resolving to one file
  (`reject_colliding_output_files`, post-open so file identity resolves
  symlink/hard-link/aliased-parent destinations — `PathIdentity` = lexical +
  `same_file::Handle`; an unreadable existing destination matches lexically only, an
  adversarial case).
- `reject_input_collisions` refuses an output that is also a linted input or the
  `--stdin-filename` (same lexical + `same_file::Handle` match), so a report can never
  truncate the source.
- `--output-file` `conflicts_with` `--diff` in clap.

## Report entries

`report::ReportEntry` carries the report display path (relativized via
`cli_support::report_display_path` against the project root = `CI_PROJECT_DIR` or cwd,
like ruff; forward-slashed, no `./` prefix; a path outside the root gets `..` segments),
and borrows the record's kept problems and optional processing-error message.

GitLab severity maps error->`major`, warning->`minor`, a file processing failure->`blocker`;
its `fingerprint` is a stable SHA-256 (`sha2`) of `(path, rule, message)` — deliberately
NOT line/column, so an edit that shifts the line keeps the issue tracked — salted to stay
unique within a report (`DefaultHasher` would not be stable across toolchains). A clean
file is a passing JUnit testcase and is omitted from GitLab.

Output is validated against authoritative sources in tests: GitLab against the vendored
`tests/fixtures/gitlab-code-quality.schema.json` (via the `jsonschema` dev-dep), JUnit by
re-parsing with `quick-xml`.
