# Editor integration (language server)

`ryl server` runs ryl as a [Language Server Protocol](https://microsoft.github.io/language-server-protocol/)
(LSP) server over stdio, so any LSP-capable editor gets ryl's diagnostics and fixes inline
as you type. It is the same lint and fix engine as the CLI, exposed over the protocol.

The server lints, formats and validates YAML against [JSON Schemas](rules/schema.md). You
choose the schemas in your config, or in opted-in
[schema header directives](rules/schema.md#in-file-directives); hovering a key or value
shows its schema title and description. Completion suggests keys and values from the
same schemas, including while an entry is incomplete. Start the server with
`--schema-store` or `RYL_SCHEMA_STORE=1` to
[look up schemas by file name](rules/schema.md#lookup-by-file-name) as well; the
`schema` rule must be on too. Read the risks there first; workspace settings cannot turn
lookup on.

## What it provides

| Capability | LSP feature | Behaviour |
| --- | --- | --- |
| Diagnostics (push) | `textDocument/publishDiagnostics` | Every enabled rule, re-linted on open and on each change. Sent only to a client that does *not* advertise the pull model (see below) |
| Diagnostics (pull) | `textDocument/diagnostic`, `workspace/diagnostic` | On-demand diagnostics for open documents, or with `diagnosticMode: "workspace"` every `*.yaml`/`*.yml` under the workspace root; result ids and long polling keep an idle workspace free |
| Fix all | `source.fixAll.ryl` code action | Applies every safe fix to the document (the `--fix` set) |
| Fix all of one rule | `source.fixAll.ryl.<rule>` code action | Applies just one safe-fixable rule's fixes (offered per rule with a diagnostic) |
| Disable a rule | `quickfix` code action | Inserts `# ryl disable-line rule:<rule>` (per line) or a first-line `# ryl disable-file` (whole file) |
| Formatting | `textDocument/formatting` | Runs [`ryl format`](formatter.md) on the document, under the `[format]` table; each YAML region of a Markdown file is formatted on its own |
| Hover | `textDocument/hover` | Diagnostic explanations and rules reference, followed by the associated schema's title and description for the key or value |
| Completion | `textDocument/completion` | Missing mapping keys, with schema annotations, and values from `enum`, `const` or a boolean type |
| Rename | `textDocument/rename`, `textDocument/prepareRename` | Rename a YAML anchor/alias and every same-name use in its document |
| File watching | `workspace/didChangeWatchedFiles` | Watches configs, YAML sources and exact local schema dependencies: config/schema changes revalidate open documents (push clients) or request `workspace/diagnostic/refresh`; any change resumes a long-polling workspace pull |

The fix-all action applies ryl's whole-file safe fixes; ryl has no per-occurrence "fix just
this one" action, because its fix engine operates per file (the per-rule fix-all is the
finest grain available, and applies only to YAML, not Markdown). Formatting needs no enabled
rule, as with the CLI, and ignores the editor's tab size: the `[format]` table decides. Only
whole-document formatting is offered, not a selected range. Format Document and Fix All
allow the [guarded indentation repair](formatter.md#guarantees), reporting repairs through
`window/showMessage`. YAML that cannot be repaired safely is left as it is: a whole YAML
file, or one region of a Markdown file while its other regions are still fixed or formatted.

When formatting or explicitly requesting fix-all, the server checks for lint options conflicting
with `[format]` and shows the same warnings as
[`ryl format`](formatter.md) through `window/showMessage`. Each warning appears once
across documents and requests, until configuration is reloaded. The warnings explain
how to align the options so format-on-save and fix-on-save do not undo each other.
Lint diagnostics, unrestricted lightbulb requests, and quickfix-only requests do not
check for formatter conflicts. Each formatting or explicit fix-all request checks the
current config, including config edits made without a client reload notification.

## Running it

```console
$ ryl server
```

The server speaks LSP over stdin/stdout; you do not run it directly but point your editor's
LSP client at the command. (`server` is a subcommand, so to lint a path literally named
`server` use `ryl check server`.) Configuration is discovered per document exactly as the CLI does
it (a `.ryl.toml` / `ryl.toml` / `[tool.ryl]` in `pyproject.toml`, or a yamllint config,
found by walking up from the file). As with the CLI, **ryl enables no rules by default**: a
file with no discovered config that enables at least one rule produces no diagnostics.

YAML and Markdown (embedded YAML) documents are both supported; the source kind is resolved
from your `[files]` globs just like the CLI. An untitled (unsaved) buffer is linted as YAML,
with config discovery anchored at the workspace root.

## Remote schema approval

A remote schema association requests access; only launcher grants, the user allowlist,
or your approval can authorize an origin. Approval diagnostics appear on the config
and affected open documents at line 1. Use the **Always allow `<origin>`** quick fix
to save approval, or **Allow once `<origin>`** for the current server session.
Both actions execute `ryl.allowSchemaOrigin`; the server never opens an approval dialog.

Always allow writes `<user-config-dir>/ryl/allowed-schema-origins` atomically and refuses
symlinks and non-regular files. A failed save reports a configuration error and still
grants access for the current session. Persistence runs on the schema worker so requests
and shutdown stay responsive. `ryl server --offline` or `RYL_OFFLINE=1` disables approval
actions and network access. The error for an ungranted origin shows the user allowlist
path. Add one origin per line and restart the language server after editing the file.
Granted origins can use cached schemas. Editor integrations should set offline mode
in an untrusted workspace, such as VS Code Restricted Mode.

Schema preparation uses one worker. Directive selections from unsaved buffers coexist
within bounded configuration groups; edits supersede obsolete selections and closing
documents releases their dependencies. Directive errors appear on the YAML source header.
Each ungranted origin gets its own diagnostic, with approval quick fixes online.
For directives, the YAML URI receives only the source diagnostics.
Pending and failed preparations appear as configuration errors. Queued preparations have
a 65-second deadline from enqueue; timeouts are final. Formatting never prepares schemas.

## Configuring it from the editor

The server reads optional settings from the client, either in `initializationOptions` at
startup or via a `workspace/didChangeConfiguration` notification (a `ryl` section is
accepted, so `{"ryl": {...}}` and a bare `{...}` both work). Changing them re-lints open
documents:

| Setting | Effect |
| --- | --- |
| `enable` (bool, default `true`) | `false` turns ryl off: no diagnostics, no actions |
| `configPath` (string) | Use this config file instead of discovering one (like `ryl check -c`) |
| `configData` (string) | Inline config text (TOML, or deprecated YAML), highest precedence (like `ryl check -d`) |
| `diagnosticMode` (string, default `"openFilesOnly"`) | `"openFilesOnly"` reports open files only, as Ruff does; `"workspace"` also reports every `*.yaml`/`*.yml` under the workspace roots through `workspace/diagnostic`, as ty's setting of the same name does. |

These are the same precedence as the CLI: `configData` > `configPath` > the discovered
project/user config. A setting of the wrong type, or an unknown `diagnosticMode`, is
reported through `window/showMessage` and ignored, keeping its default; `null` counts as
unset.

## Neovim

Neovim has a built-in LSP client. Until a `nvim-lspconfig` entry exists, register ryl
manually, for example:

```lua
vim.api.nvim_create_autocmd("FileType", {
  pattern = { "yaml", "markdown" },
  callback = function(args)
    vim.lsp.start({
      name = "ryl",
      cmd = { "ryl", "server" },
      root_dir = vim.fs.root(args.buf, { ".ryl.toml", "ryl.toml", ".git" }),
    })
  end,
})
```

Trigger the fix-all action with `vim.lsp.buf.code_action()`, or format with
`vim.lsp.buf.format()`.

## VS Code

The **ryl VS Code extension** (`owenlamont.ryl`) is published on the
[VS Marketplace](https://marketplace.visualstudio.com/items?itemName=owenlamont.ryl) and
[Open VSX](https://open-vsx.org/extension/owenlamont/ryl). It is a thin client that runs
`ryl server`, so the linting, fixing, and formatting all come from ryl itself. A
platform-specific ryl binary is bundled, so it works with no separate install; if you
already have ryl on your `PATH` or in a project environment, it uses that instead.

![ryl flagging YAML problems inline (red squiggles) in VS Code](img/vscode-extension.png)

It surfaces the language-server features described above - live diagnostics, fix-all (and
per-rule fix-all), the disable-rule quick fixes, hover, and anchor/alias rename - and adds a
`ryl.fixAll` command and a fix-on-save option. The editor's Format Document runs
[`ryl format`](formatter.md). To make ryl your YAML formatter and apply safe fixes on save:

```json
{
  "[yaml]": {
    "editor.defaultFormatter": "owenlamont.ryl",
    "editor.formatOnSave": true,
    "editor.codeActionsOnSave": {
      "source.fixAll.ryl": "explicit"
    }
  }
}
```

Like the CLI, it enables no rules until it discovers a config that turns some on. Source and
issue tracker: [owenlamont/ryl-vscode](https://github.com/owenlamont/ryl-vscode).

## Notes

- **Position encoding** is negotiated at startup (UTF-8, UTF-16, or UTF-32); ryl supports
  all three and defaults to UTF-16 when the client states no preference, so columns line up
  correctly even for multi-byte and astral-plane characters.
- **File watching** covers both the standard config filenames anywhere in the workspace
  (plus an explicit `configPath`) and `*.yaml`/`*.yml` sources, for clients that support
  dynamic `didChangeWatchedFiles` registration. Changed `configPath` settings update the
  registration. Local schema roots and local `$ref` dependencies are watched by exact path,
  including missing files, symlink targets and files with any extension. Watches are
  removed when no open document needs them, unless workspace diagnostics are enabled.
  Creating, saving or deleting a
  dependency revalidates open documents using local-only or mixed schema configurations:
  push clients receive diagnostics; pull clients with refresh support receive a refresh
  request. Unsaved schema buffers are not used. A config change re-lints open documents;
  a source change out of the editor (a `git checkout`, another editor) resumes a
  long-polling workspace pull. Files pulled in via a config's `extends:` are not
  individually watched, so re-open a document to refresh after editing those. A client
  without the capability should restart the server or reopen documents after schema edits.
- **Document sync is incremental** — the editor sends only the edited range — but ryl
  re-lints the whole reconstructed document each time (it is fast enough that this is
  invisible).
- **Disable-rule actions** insert a `# ryl disable-line` comment on its own line. A
  diagnostic *inside* a block scalar gets no disable-line action (a `#` there would be
  scalar content, not a directive) — use the whole-file disable or a config-level ignore
  for those.
- **Rename** targets YAML anchors/aliases only (not Markdown-embedded YAML), and is scoped
  to the document the anchor lives in: a name reused across a `---`/`...` boundary is a
  distinct anchor and is left untouched.
- **Push vs pull is chosen per client, never both.** The server advertises the pull model
  (`textDocument/diagnostic`) *and* can push (`textDocument/publishDiagnostics`), but emits
  only one per document: if the client advertises pull support, the server relies on pull and
  does not push. The LSP spec does not say how the two models interact when a server supports
  both, and clients that keep them in separate diagnostic collections (VS Code via
  `vscode-languageclient`) would otherwise show every problem twice. A client that does not
  advertise pull (older editors) still gets pushes as before. After a config change, a pull
  client is asked to re-pull via `workspace/diagnostic/refresh` (if it advertised
  `refreshSupport`), since its gated-off push results would otherwise leave stale diagnostics
  on screen; a pull client without that capability re-pulls only on its own cadence.
- **Only open files are diagnosed by default.** In the default `openFilesOnly` mode a
  client that supports dynamic registration (VS Code does) is told not to pull
  `workspace/diagnostic` at all, so it clears a file's diagnostics when the file closes.
  Any other pull client gets a workspace pull that walks no files and is held open,
  answered only to clear a file the client has just closed. A push client only ever gets
  open documents, whatever the mode.
- **Workspace pull diagnostics**, with `diagnosticMode: "workspace"`, cover
  `*.yaml`/`*.yml` files under each workspace root (git-ignored files excluded); Markdown and files matched only by custom `[files]` globs
  are diagnosed when opened or pulled individually. The scan runs on a background thread
  (so editing, hover, and other requests stay responsive while it works) and lints files
  in parallel across CPU cores, in batches. A new pull supersedes any in-flight one, and a
  `$/cancelRequest` (and shutdown) stops it promptly: the directory walk is cancelled per
  entry and the lint pass per batch, so only an in-flight batch is not interrupted.
- **A workspace pull streams its results** when the client offers a `partialResultToken`
  (VS Code does): changed files go out as `$/progress` batches while the scan is still
  running — the first batch immediately, then at most one every 50 ms — so a large repo
  fills the Problems panel progressively instead of in one jump at the end. Files that are
  still `unchanged` are not streamed (they would tell the client nothing sooner) and come
  back in the response, which is otherwise empty: a streamed report is never repeated.
- **Workspace pulls are long-polled, so an idle workspace costs nothing.** Every report
  carries a `resultId` fingerprinting that file's diagnostics; a later pull that sends the
  same id back is answered `unchanged`. When *every* file would be `unchanged` (a clean
  workspace included) the server does not answer at all — it holds the request open, as the
  LSP suggests for a workspace request that "can be long running", and responds only once an
  edit, a watched-file change, or a config change makes something differ. This matters
  because `vscode-languageclient` re-issues `workspace/diagnostic` a fixed two seconds after
  every response with no client-side knob, so answering an idle pull just books another full
  repo walk and lint two seconds later. A held request is still answered on
  `$/cancelRequest` and at shutdown, so the client never waits on it forever.
- **Disable-rule actions are offered for YAML documents only** — in Markdown the
  diagnostic's line is a host-file line whose embedded YAML carries a prefix, so a raw
  comment insert would be unreliable; Markdown documents get the fix-all action (which is
  region-aware) instead.
- A missing config or one that enables no rules produces **no diagnostics** — the editor
  stays quiet, matching ryl's "no rule is on unless you enable it" philosophy. A
  **malformed** config (which would make `ryl` exit non-zero on the CLI) is reported once
  via `window/showMessage`, and as an error on line 1 of each open document, so you know
  linting is off.
- The server is compiled in by default. A minimal build without it (and without its
  dependencies) is available via `cargo install ryl --no-default-features`.
