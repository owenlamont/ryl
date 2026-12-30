---
name: lsp-server
description: >-
  Use when changing `ryl server` (`src/lsp/`) — diagnostics (push, pull, and the
  long-polled workspace scan), code actions, hover, completion, rename, or position
  encoding. Covers the module split, the cancellable background scan, and the
  UTF-16 column trap that BMP fixtures pass vacuously.
---

# Language Server

`ryl server`, `src/lsp/`, behind the default-on `lsp` cargo feature: a synchronous
`lsp-server`+`lsp-types` adapter over the engine. User docs:
`docs/editor-integration.md`.

## Layout

`serve(&Connection)` runs the handshake + message loop; `run()` wires stdio and drops the
connection before `io_threads.join()` so the writer thread finishes. `mod.rs` holds
`Server`, the message loop and notifications. `Server` methods also live in `requests`,
`target` (URI → path, config, source kind) and `workspace_diagnostic` (the background
scan and held pull). `capabilities` covers the handshake, `settings` the client options,
`config_errors` the config-failure diagnostics.

The connection-free logic lives in submodules so it is unit/property testable:
`encoding` (position math + `uri_to_path`/`path_to_uri`), `analysis` (lint/fix → LSP),
`actions` (code-action builders), `hover`, `completion`, `schema_position`, `rename`.

## Diagnostics

Source diagnostics (`publishDiagnostics`) are gated on `Server::delivery` ==
`Delivery::Push` (`diagnostic_delivery`), so a pull-capable client gets diagnostics
once via pull, not twice — clients like VS Code merge the two channels. Remote-origin
approval errors appear at line 1 of affected open documents and also identify the
association in a separate config-file diagnostic; config files are outside the YAML
source pull model.

`Settings::diagnostic_mode` (`diagnosticMode`, after ty) defaults to `openFilesOnly`. A
client with `textDocument.diagnostic.dynamicRegistration` gets no static
`diagnostic_provider`; `register_diagnostics` registers it after `initialized` with
`workspaceDiagnostics` following the mode, and a mode change unregisters and re-registers
it. That registration is what makes VS Code stop pulling the workspace and clear a closed
file itself (`vscode-languageclient`'s `forgetDocument` keeps a closed file's diagnostics
while `workspaceDiagnostics` is on). A static client in `openFilesOnly` gets a scan of no
roots (so earlier workspace reports are cleared, then the pull is held), plus
`Server::closed`: each file it closes is fed into the next scan as an uncovered previous
id, since its last document pull went out before `didClose`.

Pull diagnostics are `textDocument/diagnostic` + `workspace/diagnostic`, the latter over
a per-entry-cancellable `discover::gather_yaml_from_dir_cancellable` walk of every root,
deduped. It runs on a background worker thread — so the message loop stays responsive —
lints files in parallel via `rayon`, and is cancellable via `$/cancelRequest`/shutdown
through an `AtomicBool` the worker checks (the walk per entry, the lint per `SCAN_BATCH`
batch, so only an in-flight batch is uninterruptible). A new pull supersedes/cancels any
in-flight one (bounding workers); `serve` joins outstanding workers before returning.

Each report carries a `result_id` (`analysis::result_id`, SHA-256 of the serialized
diagnostics; `None` for a clean file, which is then omitted), so a matching
`previousResultIds` entry answers `Unchanged`, and a previously-reported path the walk no
longer covers is cleared with an empty, id-less report.

## The long poll

**`workspace/diagnostic` is long-polled** (#408, after ty): the VS Code client re-pulls
a fixed 2 s after every response with no knob, so an all-`Unchanged` report (an empty one
included) is *not* answered — `finish_scan` parks it in `Server::pull` and `wake`
re-scans on the next didOpen/didChange/didClose/watched-file/config notification.

A worker cannot see session state, so scans return over `scan_tx`/`scan_rx` into a
`crossbeam_channel::select!` in `run_loop`, and `Server::revision` (bumped by those
notifications) stops a scan that raced a change from suspending on a stale report. A
parked pull is answered on `$/cancelRequest`, when a new pull supersedes it, and at
shutdown. The watcher registration covers `**/*.{yaml,yml}` as well as config names so an
out-of-editor change can wake it; `is_config_uri` keeps a source change from being taken
for a config one.

A `partialResultToken` switches `ReportSink` from bulk to streaming: the scan lints in
`SCAN_BATCH` batches (also the cancellation granularity) and `Full` reports go out as
`$/progress` batches — the first at once, then per `STREAM_INTERVAL` — while `Unchanged`
ones are held for the response, so nothing is sent twice. `ScanOutcome::streamed` then
forces an answer: having streamed, the request can no longer be held open.

## Other capabilities

`source.fixAll.ryl` + per-rule `source.fixAll.ryl.<rule>` (via `fix::SAFE_FIX_RULE_IDS`,
plus a `fix::UNSAFE_FIX_RULE_IDS` rule whose unsafe fix the config applies; YAML only) +
a `quickfix` "Fix all `<rule>` problems (unsafe fix)" for one the config leaves off, never
under `source.fixAll`, which `codeActionsOnSave` runs + `quickfix` disable-rule inserts
(`# ryl disable-line` / first-line `# ryl disable-file`; the disable-line is suppressed
for a diagnostic inside a block scalar, where a `#` would be content not a directive,
via `protected_scalar_lines`);
`textDocument/formatting` (`ryl format` via `rewrite_str`, no enabled rule needed; no range
formatting); hover (rule + message + docs link for a covered diagnostic, then escaped
schema title/description from the prepared per-document selection);
anchor/alias `rename` + `prepareRename` (parser scanner tokens, document-scoped, YAML
only); and INCREMENTAL sync (ranged edits applied via `encoding::offset_at`). The engine
has no per-occurrence fix; code actions honour `context.only`.

## Configuration

Resolved per document via `discover_config_with` and `LocalSchemasEnv` (full CLI
precedence incl. `YAMLLINT_CONFIG_FILE`), layering the client's `Settings`
(`initializationOptions` /
`workspace/didChangeConfiguration`: `configPath`/`configData`/`enable`, CLI-equivalent
precedence, plus `diagnosticMode`). `read_setting` reports a mistyped or unknown value via
`showMessage` and ignores it; `null` counts as unset.
Schema association source text is read by the schema worker before taking its state lock.
`LocalSchemasEnv` returns typed `NeedsRemotePreparation` through the resolved config at
the first remote resource; local schemas retain normal preparation. `schema_preparation`
owns a lazy single worker shared by document diagnostics and workspace scans. The
service keeps one queued entry per config and processes entries in order. Local schema
roots and local references (including attempted missing paths, any extension) are recorded
during preparation and dynamically watched by exact path for create/change/delete.
Dependency events invalidate preparations and refresh open documents, including local-only
configs without constructing the network service. Unrelated events only wake workspace
pulls. Changed `configPath` settings update the config registration. Clients without
dynamic registration must restart/reopen after schema edits; unsaved schema buffers are
not overlays. Session grants
and the HTTP cache survive. Queued
preparations have a 65-second deadline from enqueue; cancellation and expiry are terminal.
Newer revisions replace queued
entries for the same config. Dispatch returns a config-error diagnostic while
preparation is pending and refreshes diagnostics when work completes. No fetch runs on
dispatch or under the service state lock. Formatting skips schema preparation.
Opted-in schema modelines use unsaved document text, per-document headers and the same
worker/grant boundary. Selections coexist in bounded config groups, tagged with document
revisions; edits cancel obsolete work and closing releases dependencies. Directive
errors blame their source headers and never publish separate config diagnostics onto
the YAML URI. Local candidates are confined before watcher registration.

Unapproved origins produce approval diagnostics with Always allow `<origin>` and
Allow once `<origin>` quick fixes through `ryl.allowSchemaOrigin`. The optional second
command argument selects persistence (default true); false grants only session access.
There are no approval dialogs. Always allow persists on the same worker and returns an
event for dispatch to apply the session grant; failed saves report a config error and
still grant session access.
Allowlist updates hold an exclusive sibling-file advisory lock across read-modify-rename;
acquisition retries for at most 1 s before reporting a failure and granting session access.
Grants come only from launcher flags/environment, the user allowlist and approval commands.
`--schema-store` lookup uses the same per-document request (`Request::listed`). Its
failures are findings, except an ungranted reference, which awaits approval as above.
`Session::lookups` keeps each result, failures included, so edits do not prepare the
schema again. All configurations share it. It has one retention limit, and a schema past
it becomes a finding. Closing a document or approving an origin drops failures and unused
schemas; a configuration change drops everything. Closing does not refresh other open
documents, so a refused one is tried again at its next edit or reopening. Without
directives, documents use the configured schemas already prepared for their config.
Offline disables approval actions and networking. `serve_with_schema_env` injects trusted
test environment/dependencies and deadlines; `tests/lsp_server/schema.rs` executes
approval commands.

Config-file changes go through `handle_config_change` via a dynamic
`didChangeWatchedFiles` registration: a push client gets a re-lint+re-push, a pull
client (whose pushes are gated off) is asked to re-pull via
`workspace/diagnostic/refresh` when it advertised `refreshSupport`
(`client_supports_diagnostic_refresh`), else it re-pulls on its own cadence.
`workspace/configuration` pull is deferred. A rule-less/absent config or `enable:false`
lints nothing silently; a malformed one lints nothing but is surfaced once via
`window/showMessage` (no hard exit-2).

## Position encoding is the one load-bearing piece

Schema hover and completion read `Document::schema_target`, refreshed by document
updates and config/schema invalidation for push and pull clients. Never call config
discovery or queue preparation from either request. Hover also reads cached diagnostics.
Cache targets only when `schema_for` matches or schema directives are enabled during
document analysis. A request without a cached target returns before extracting Markdown
or constructing a `TextVersion`.
`rules::schema::hover` hit-tests projection key/value spans and structurally walks the
prepared registry; validator annotations disappear for invalid instances. Follow only
literal properties, homogeneous items and static references, carrying draft and `$id`
scope. Bound traversal to 128 steps, detect repeated schema/path states, and escape
bounded annotations as text. Alias/merge documents and ambiguous paths receive no
schema hover. `tests/lsp_server/schema.rs` pins the supported paths and read-only behavior.

Completion inserts a marker word at the cursor and finds the scalar holding it in the
projection, whose path and span give the schema location and the edit. When the marked
text does not project, a second attempt drops everything below the cursor's line and
closes open flow collections, so keys below the cursor are then unknown. It shares the
document walk, schema navigation, Markdown and BOM mapping, and annotations with hover,
but follows every shape that could apply where hover needs a single one.
`tests/lsp_server/completion.rs` exercises the protocol and applies the returned edits.

LSP columns are UTF-16 code units by default (NOT ryl's 1-based code-point columns);
`encoding::problem_range`/`offset_at` walk the line CR-aware via `line_syntax` and the
negotiated encoding (UTF-8/16/32), so multibyte/astral-plane columns need real
surrogate-pair fixtures (BMP `café`/`å` pass vacuously).

## Build

`lsp-types` 0.97 forces a benign `bitflags` 1-vs-2 duplicate, allowlisted in
`clippy.toml`. The `lsp` feature must stay compilable out: CI runs `cargo clippy
--no-default-features` (the LSP tests are `#![cfg(feature = "lsp")]`).
