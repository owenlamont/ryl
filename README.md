# ryl

ryl is a fast YAML linter and formatter written in Rust. It checks YAML style,
applies safe lint fixes, and formats files with configurable layout. It is usable
today, but edge-case behaviour is still maturing.

Full documentation lives at <https://ryl-docs.pages.dev/>.

ryl reads YAML as 1.2 and, by default, writes output a YAML 1.1 reader also
understands. See [YAML version compatibility](https://ryl-docs.pages.dev/yaml-version/)
for how version directives and implicit types affect linting and formatting.

Coming from yamllint? See the [migration guide](https://ryl-docs.pages.dev/getting-started/migrating-from-yamllint/).

## Quick start

Available presets: `default`, `relaxed`, `ansible`, `cloudformation` (including SAM),
`home-assistant`, `kubernetes` (including Kustomize), `github-actions`, `compose`,
`helm`, and `gitlab-ci`. See [Configuration presets](https://ryl-docs.pages.dev/config-presets/).

ryl enables no rules by default, so it needs a configuration or `--enable` that
turns rules on. `--enable ALL` runs every rule for a one-off run, and
`--enable <RULES>` runs just the named rules; for a project,
drop a `.ryl.toml` at the root (see
[Configuration](https://ryl-docs.pages.dev/getting-started/quickstart/)).

`ryl check` is the lint subcommand and the recommended form; `ryl format` is the
formatter. Bare `ryl <paths>` still lints identically but is deprecated: it
prints a warning to stderr (silenced by `--no-warnings`) and a later release will
remove it, so prefer `ryl check`.

```bash
# Create a starter .ryl.toml (or use --preset kubernetes)
uvx ryl init

# Using uv (Python)
uvx ryl check --enable ALL .

# Omit selected rules and files without writing a config
uvx ryl check --enable ALL --disable line-length,truthy,document-start --exclude pnpm-lock.yaml .

# Using npx (Node.js)
npx @owenlamont/ryl check --enable ALL .

# Format in place, or check formatting in CI
uvx ryl format .
uvx ryl format --check .
```

For `prek` / `pre-commit` integration, see
[ryl-pre-commit](https://github.com/owenlamont/ryl-pre-commit).

## Installation

```bash
curl -LsSf https://github.com/owenlamont/ryl/releases/latest/download/install.sh | sh  # install script (Linux, macOS)
uv tool install ryl                 # uv
npm install -g @owenlamont/ryl      # npm
pip install ryl                     # pip
cargo install ryl                   # cargo
pixi global install ryl             # conda-forge
winget install owenlamont.ryl       # winget (Windows)
brew install ryl                    # Homebrew
mise use -g aqua:owenlamont/ryl     # mise
scoop bucket add orb https://github.com/o-l-a-v/scoop-bucket
scoop install ryl                   # Scoop (Windows, community bucket)
```

Building from source (`cargo install`, or a `pip` sdist) needs Rust 1.101 or
newer. The prebuilt wheels, npm, conda-forge, winget and Scoop packages do not,
and Homebrew builds with its own Rust where it has no prebuilt bottle.

In GitHub Actions, use [ryl-action](https://github.com/marketplace/actions/ryl-action):

```yaml
- uses: owenlamont/ryl-action@v0.32.0
```

## Status and scope

- Validate YAML with project-supplied [JSON Schemas](docs/rules/schema.md), using
  local JSON or YAML files, or HTTPS resources behind user origin grants. Optional
  schema headers select schemas per document, and `--schema-store` looks up schemas for
  well-known files by name; `--offline` uses cached resources only.
- Import static Prettier, yamlfmt, dprint pretty_yaml, Biome or yamlfix settings with
  `ryl --migrate-configs --migrate-from prettier`. Add `--migrate-write` to apply;
  opt into suppression-comment conversion separately with `--migrate-directives`.
  See [formatter migration](docs/getting-started/migrating-from-formatters.md).
- `ryl format` formats YAML in place without enabling lint rules. Its `--check`
  and `--diff` modes preview changes without writing; `[format]` in TOML controls
  the style. It also formats embedded YAML in Markdown with `--markdown`.
  Retain optional quotes with `keep-quotes = true`, or configure prose with
  `prose-wrap = "preserve"`, `"always"` or `"never"`.
- [Protect formatting](docs/directives.md#formatter-only-suppression) with own-line
  `# ryl format-ignore` for the next node, or `format-disable` / `format-enable`
  for a region. Lint checks and `ryl check --fix` remain active.
- ryl includes 31 rules, including `schema`, `sequence-ordering`, `tags`, `merge-keys`,
  `block-scalar-chomping`, `unicode-line-breaks`, `yaml-directive` and
  `schema-dependent-values`. The rule reference
  and per-rule pages are at <https://ryl-docs.pages.dev/rules/>.
- Auto-fixing (`--fix`) is supported for `braces`, `brackets`, `colons`,
  `commas`, `comments`, `comments-indentation`, `document-end`,
  `document-start`, `empty-lines`, `hyphens`, `key-ordering`,
  `new-line-at-end-of-file`, `new-lines`, `quoted-strings`, `sequence-ordering`,
  `trailing-spaces`,
  `truthy` (case only, e.g. `True` to `true`), and `yaml-directive` (under
  `target-version = "1.2"`). The set of rules that may
  apply fixes is configurable via the TOML `lint.fixable`/`lint.unfixable`
  keys. Add `--unsafe-fixes` for opt-in fixes to ambiguous scalar spellings;
  top-level `source-version` selects the interpretation preserved during conversion.
  See [YAML version compatibility](docs/yaml-version.md).
- `--diff` previews those safe fixes as a unified diff on stdout instead
  of writing them (modelled on `ruff check --diff`); it is mutually
  exclusive with `--fix`, works with stdin, and exits `1` iff some file
  would change.
- TOML is the recommended configuration format and supports
  the `lint.fixable`/`lint.unfixable`
  fix policy, `[lint.per-file-ignores]`, and rule options such as
  `allow-double-quotes-for-escaping`.
- TOML assigns each file a source kind via the `[files]` table
  (`yaml = [...]`, `markdown = [...]`). The legacy `yaml-files` key is YAML-only;
  in TOML use `[files].yaml`.
- YAML embedded in Markdown (front matter and fenced `yaml`/`yml` blocks)
  can be linted by listing globs under `[files].markdown`; diagnostics map back
  to the Markdown file. It is off by default; `--fix` writes safe fixes back into
  the embedded blocks and `--diff` previews them at the host-file level. See
  <https://ryl-docs.pages.dev/markdown/>.
- YAML configuration (`.yamllint`, `.yamllint.yml`,
  `.yamllint.yaml`, including the `default`, `relaxed`, and `empty` presets via
  `extends`) still works but is deprecated and warns; convert it with
  `ryl --migrate-configs --migrate-write`.
- `--list-files` prints the files ryl would lint (after ignores and
  config discovery) and exits, without running rules. `--no-warnings`
  suppresses warning-level diagnostics in the output. `--strict` turns a
  run with only lint warnings into exit code `2`; TOML `[lint] strict = true` enables the
  same behavior for a project, and `--no-strict` overrides the config.
  `--enable <RULES>` runs exactly the
  listed rules (comma-separated IDs, or `ALL`) in place of the config's
  selection, and needs no config file. `--disable <RULES>` subtracts from the
  selected lint rules. `--exclude <GLOBS>` replaces config file exclusions;
  globs use the current directory and also exclude explicitly named files.
  `--disable` and `--exclude` accept comma-separated values and may appear once per
  command.
- `ryl check --output-format` also writes JUnit, GitLab Code Quality and SARIF reports.
  See [output formats](docs/output-formats.md).
- `ryl check` and `ryl format` cache results by content and configuration.
  Use `--no-cache` to bypass the cache or `--cache-dir PATH` to place it elsewhere.
  See [caching](docs/getting-started/quickstart.md#caching).
- Pass `-` as the input to read YAML from stdin (ruff convention). Add
  `--stdin-filename <PATH>` so diagnostics, project-config discovery,
  and path-based filtering (`yaml-files`, per-file-ignores, per-rule
  `ignore`) use that filename. Without it, diagnostics are labelled
  `<stdin>`, config is anchored at the current working directory, and
  all path-based filtering is skipped so every enabled rule runs.
  `-` cannot be combined with other inputs; `--fix` cannot read from
  stdin, but `--diff` can.
- `ryl server` runs ryl as a Language Server (LSP) over stdio, giving
  editors inline diagnostics, JSON Schema validation, hover and completion, a
  `source.fixAll.ryl` code action, and formatting via `ryl format`. It is built in
  by default (a minimal binary without it builds with
  `cargo install ryl --no-default-features`). See
  <https://ryl-docs.pages.dev/editor-integration/>.
- Run `ryl --help` for the authoritative CLI reference.

For installation walkthroughs, configuration presets, and per-rule
documentation, see the docs site.

## Performance

The chart times ryl against yamllint and four formatters on pinned real-world
YAML: single files from 1 KiB to 9.4 MiB, and 1 to 10,000 files of under 16 KiB
(98% of the 76,000 YAML files in the 40 pinned repos are under 16 KiB). Both axes
are logarithmic.

![Lint and common-work format: wall time and peak memory](https://raw.githubusercontent.com/owenlamont/ryl/main/img/benchmark.svg)

The format panel uses **common work**, the matching settings listed below. Median of
10 runs; peak RSS is the median of 3 more. Every number comes from one run on a
GitHub-hosted `ubuntu-26.04` runner: AMD EPYC 9V45, 2 cores and 4 threads.

| Format, wall time | ryl | Biome | yamlfmt | dprint + pretty_yaml | Prettier |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 KiB file | 3.4 ms | 12 ms | 2.9 ms | 8.9 ms | 92 ms |
| 16 KiB file | 4.4 ms | 13 ms | 4.2 ms | 12 ms | 125 ms |
| 0.9 MiB file | 42 ms | 62 ms | 118 ms | 270 ms | 1.26 s |
| 2.0 MiB file | 56 ms | 77 ms | 176 ms | 364 ms | 1.69 s |
| 9.4 MiB file | 385 ms | 556 ms | 1.11 s | 2.50 s | 9.58 s |
| 1,000 files | 48 ms | 64 ms | 194 ms | 153 ms | 2.76 s |
| 10,000 files | 466 ms | 557 ms | 1.94 s | 1.52 s | 23.0 s |

| Format, peak memory | ryl | Biome | yamlfmt | dprint + pretty_yaml | Prettier |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 KiB file | 10 MiB | 28 MiB | 5.5 MiB | 20 MiB | 64 MiB |
| 16 KiB file | 11 MiB | 29 MiB | 6.4 MiB | 20 MiB | 79 MiB |
| 0.9 MiB file | 22 MiB | 44 MiB | 76 MiB | 42 MiB | 367 MiB |
| 2.0 MiB file | 27 MiB | 47 MiB | 117 MiB | 57 MiB | 440 MiB |
| 9.4 MiB file | 119 MiB | 130 MiB | 681 MiB | 237 MiB | 1.8 GiB |
| 1,000 files | 13 MiB | 51 MiB | 18 MiB | 23 MiB | 238 MiB |
| 10,000 files | 18 MiB | 236 MiB | 100 MiB | 25 MiB | 275 MiB |

| Lint, `extends: default` | 1 KiB | 9.4 MiB | 1,000 files | 10,000 files |
| --- | ---: | ---: | ---: | ---: |
| ryl | 3.3 ms | 375 ms | 35 ms | 319 ms |
| yamllint | 69 ms | 19.5 s | 3.19 s | 32.5 s |

Where ryl does not win:

- **Time:** yamlfmt formats a single file of up to 16 KiB up to 0.6 ms faster. ryl has
  the lowest median everywhere else.
- **Memory:** yamlfmt uses less for files up to 64 KiB and for up to 100 files.

Profiles and what they cannot equalise:

- **Common work** (charted): settings that ask every tool for the same style. ryl
  `quote-style = "single"`, `keep-quotes = true`, `max-blank-lines = 1`,
  `comment-spacing = 1`, `comment-starting-space = "preserve"`, `brace-spacing = true`,
  `sequence-expand = "auto"`, `mapping-expand = "auto"`; yamlfmt
  `retain_line_breaks_single`, single quotes, `pad_line_comments: 1`,
  `trim_trailing_whitespace`; dprint `preferSingle` quotes, `preferSingleLine`, trailing
  whitespace trimming off; Prettier and Biome single quotes. ryl's output shares
  97–99.5% of its lines with each of the others.
- **Defaults**: each tool with no style settings, so each does different work. ryl
  shares 91–92% of its lines with each of the others.
- **Lint**: yamllint reads `extends: default` and ryl reads the TOML that
  `ryl --migrate-configs` writes from the same file. On the benchmark inputs they
  share 93,384 diagnostics. yamllint alone reports 317: 197 `trailing-spaces`,
  80 `braces`, 21 `comments`, 9 `comments-indentation`, 6 `colons` and
  4 `empty-lines`. ryl alone reports 12: 11 `comments` and 1 `indentation`. These are
  diagnostic comparisons, so differently worded reports at the same location can count
  separately.

Every run gets a fresh copy of its inputs and an empty cache directory, with
ryl's and Prettier's caches off and dprint's incremental mode off; dprint keeps
its compiled plugin, an install artifact. Tools alternate order run to run.
yamlfmt is the native release binary, not a launcher; ryl, Biome, dprint and yamlfmt may
use several threads, Prettier and yamllint one. Inputs are files every tool
accepts under every profile, which excludes Helm templates and other non-YAML.
Each size point is a different file, so content varies along that axis.

| Tool | Version |
| --- | --- |
| ryl | `main` after 0.31.0 (4bee17d0) |
| yamllint | 1.38.0 |
| yamlfmt | 0.21.0 |
| Biome | 2.6.12 |
| Prettier | 3.10.3 |
| dprint + pretty_yaml | 0.67.2 + 0.6.0 |

The [benchmark script](scripts/benchmark_yaml_tools.py) reruns everything and draws
the chart; `--tool-versions latest` uses the newest release of each tool instead of
the pins in `scripts/benchmark_tool_versions.toml`, and records the versions used.
The [benchmark workflow](.github/workflows/benchmark.yml) runs it on a GitHub runner.

## Acknowledgements

This project exists thanks to the tooling and ecosystems around YAML
linting and developer automation, especially:

- [yamllint](https://github.com/adrienverge/yamllint) - for giving me the
  shoulders to stand on and the source of many of the automated tests
  that ryl uses now to check for behaviour parity. Copying the behaviour
  of an existing tool is infinitely easier than building one from
  scratch - there'd be no ryl without yamllint.
- [ruff](https://github.com/astral-sh/ruff) - for showing the power of
  Rust tooling for Python development and inspiring the config and API
  for ryl.
- [rumdl](https://github.com/rvben/rumdl) - for giving me another
  template to follow for Rust tooling.
- [saphyr](https://github.com/saphyr-rs/saphyr) - ryl's vendored YAML DOM
  is derived from saphyr, and saphyr's developers were very patient in
  showing some of the nuance and complexity of parsing YAML which I was
  embarrassingly ignorant of when starting ryl.
- [granit-parser](https://github.com/bourumir-wyngs/granit-parser) - a
  `saphyr-parser` fork with comment and style metadata; ryl's own parser,
  `ryl-yaml-parser`, is forked from granit-parser 2.0.0.
- [esbuild](https://github.com/evanw/esbuild) and
  [biome](https://github.com/biomejs/biome) - for providing the "binary
  wrapper" blueprint for distributing high-performance native tools via
  NPM.
