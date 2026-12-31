---
name: ryl
description: >-
  Fast YAML linter and formatter. Use when checking or formatting YAML, setting
  up YAML tooling, or migrating from other YAML tools. Covers rule selection, exit codes,
  safe fixes versus formatting, TOML configuration, output formats, directives,
  and YAML embedded in Markdown.
license: MIT
---

# ryl

ryl is a fast YAML linter and formatter built for programmatic use: stable exit
codes, machine-readable output, in-place edits, and stdin support.

Install: `pip install ryl`, `cargo install ryl`, or `npm i -g @owenlamont/ryl`.
`ryl self update` upgrades only a ryl installed by the release install scripts.
Pre-commit via `owenlamont/ryl-pre-commit`: `ryl-check` and `ryl-format`, plus
`ryl-check-markdown` and `ryl-format-markdown` for embedded YAML. GitHub Actions:
`owenlamont/ryl-action@v0.32.0` (default `args: check .`).

## Critical: ryl has no default-on rules

ryl never enables a rule unless a configuration or `--enable` turns it on. When it has a
file to lint and neither `--enable` nor a config that enables a rule, it exits `2`, not
`0` (an empty or fully-ignored input set still exits `0`). Always give it a
config or `--enable` first:

```bash
ryl check --enable ALL .                    # quick: every rule, including ryl-only rules
ryl check --enable truthy,line-length .     # run only these rules, config or not
ryl check --enable ALL --disable line-length,truthy --exclude 'generated/**' .
```

`--enable` takes comma-separated rule IDs or `ALL` (every rule, ryl-only ones included)
and replaces the config's rule selection for that run.
`--disable` subtracts comma-separated IDs or `ALL` after selection; `--exclude`
replaces configured exclusions, including for explicit files. `--enable` is repeatable;
pass `--disable` and `--exclude` once each.
For `format`, `--disable` suppresses lint conflict warnings without disabling
formatting passes.

Or commit a `ryl.toml` / `.ryl.toml` (in `pyproject.toml`, prefix the tables with
`tool.ryl`, so `[lint.rules]` becomes `[tool.ryl.lint.rules]`):

```toml
# ryl.toml
[lint.rules]
trailing-spaces = "enable"
new-line-at-end-of-file = "enable"
```

`ALL = "enable"` under `[lint.rules]` turns on every rule at its defaults; an explicit entry
for a rule wins over it.

## Run and branch on exit codes

Create `.ryl.toml` with `ryl init`, optionally using `--preset kubernetes` or
another [ecosystem preset](https://ryl-docs.pages.dev/config-presets/).
Existing local project configs are refused; ancestor configs are not inherited.

```bash
ryl check <path|file ...>    # files and/or directories; `ryl check .` recurses, honouring .gitignore
ryl check --list-files .      # preview which files would be linted, then exit
```

Exit codes from a plain lint run (`--fix`/`--diff` differ, see below):

- `0`: no errors (warnings still exit `0` unless strict mode is enabled).
- `1`: error-level findings, invalid YAML, or an unreadable path.
- `2`: usage error (no inputs, bad flags), no rules enabled by config or `--enable`,
  strict mode with only lint warnings, or a named Jinja template (first line `#!jinja|yaml`
  or `#!yaml_jinja`), which a directory scan skips instead.

Enable strict mode with `--strict` or TOML `[lint] strict = true` to make lint
warnings fail (exit `2`). `--no-strict` overrides configuration; `--no-warnings` suppresses
lint warnings, configuration warnings and deprecation notices. Deprecation notices
alone do not fail strict mode.

## Fix or preview

- `ryl check --fix` applies safe lint fixes in place, then reports remaining problems.
- `ryl check --diff` previews those fixes as a unified diff on stdout. It writes
  nothing and exits `1` if any file would change.
- BOM/UTF-16/32 input emits no applicable text patch, but decoded changes still exit
  `1`. Other unrepresentable patches are skipped with a notice.
- `--fix` leaves parse errors unchanged and exits `1`, except for guarded indentation
  repair: verified repairs can be written and exit `0`, with a repair notice. See
  [formatter guarantees](https://ryl-docs.pages.dev/formatter/#guarantees).

`ryl format` formats YAML in place without enabling lint rules. Use `ryl format --diff`
to preview a patch without writing, or the formatter's check mode to report pending
changes without a patch. Both exit `1` if formatting would change a file, or if a
refusal leaves a document unformatted; the refusal is reported as its rule's finding.
It reads `[format]` in TOML and handles Markdown with `--markdown`.
Formatter indentation defaults to 2; set top-level `indent-width` to keep another
width. Lint indentation still defaults to `consistent`.
Under `[format]`, `keep-quotes = true` retains optional scalar quotes;
`prose-wrap = "preserve"`, `"always"` or `"never"` controls prose reflow.
Do not combine explicit `prose-wrap` and `fold-long-lines` settings.

Formatting adds quotes required by enabled `quoted-strings` settings unless
`quote-style = "preserve"`. Scoped `[format] prose` entries control expression
break points with `prose-wrap = "always"`; see
[expression wrapping](https://ryl-docs.pages.dev/formatter/#expression-wrapping).

## JSON Schema validation

Enable the TOML-only `schema` rule and associate local schema paths or HTTPS URLs
with file globs. Local schemas may be JSON, or YAML in `.yaml`/`.yml` files; remote
schemas must be JSON. Remote origins require independent user grants through
`--schema-allow-origin ORIGIN`, `RYL_SCHEMA_ALLOWED_ORIGINS` or the user allowlist.
Project configuration cannot grant access. `--schema-store` or `RYL_SCHEMA_STORE=1`
looks up schemas by file name in ryl's built-in list and fetches them from other
people's sites; it needs the `schema` rule on. Use it only when the user asks.
`--offline` permits cached schemas only; formatting never loads schemas.
A configured schema that fails to load exits `2`; validation findings, and a looked-up
schema that cannot be used, exit `1`.

Opt into per-document `# yaml-language-server: $schema=...` or `# $schema: ...`
headers with `[lint.rules.schema] directives = true`. Headers cannot enable the
rule or grant origins; `none` skips a document. See the
[schema rule](https://ryl-docs.pages.dev/rules/schema/) for confinement and limits.

## Machine-readable output

`ryl check -f/--output-format`: `parsable` or `github` (line-oriented, stderr) for parsing
diagnostics; `junit`, `gitlab` or `sarif` (stdout) for CI report artifacts.
`--output-format` is repeatable and each `-o/--output-file` binds to the preceding
format, so console + a report file can be produced together:

```bash
ryl check --output-format github --output-format gitlab -o code-quality.json .
```

A TOML `[output]` file path must stay inside the config's folder, or ryl exits `2`;
`--output-file` can write anywhere.

Formatter check mode accepts one `--output-format`; it has no `-f`, `--format`, or
`-o` alias. See the [formatter guide](https://ryl-docs.pages.dev/formatter/) for
the check-mode command.

## Configuration: YAML vs TOML

- **TOML** (`ryl.toml`, `.ryl.toml`, `[tool.ryl]`) is the native format and holds
  `[lint.rules]`, `[format]`, `[files]` globs, `[markdown]` embedding, `[output]`
  destinations, per-line ignores, and ryl-only rules.
- **YAML** (`.yamllint`, `YAMLLINT_CONFIG_FILE`) is deprecated but remains
  yamllint-compatible (`extends: default`/`relaxed`, presets). Loading YAML prints
  a migration warning. `YAMLLINT_CONFIG_FILE` takes a YAML config only: a
  `.toml` target errors (use `-c`/`-d` or project discovery for ryl TOML).

Migrate yamllint or a static formatter setup with `ryl --migrate-configs`;
select `--migrate-from prettier`, `yamlfmt`, `dprint`, `biome` or `yamlfix` when needed.
Representable source defaults are imported too; inspect warnings for parity gaps.
Add `--migrate-directives` separately to convert source suppression comments,
including when native config already exists. Preview first; `--migrate-write`
applies changes. Unproven source scopes are retained with warnings.
See [formatter migration](https://ryl-docs.pages.dev/getting-started/migrating-from-formatters/).

## Stdin, directives, Markdown

- `-` reads stdin; pair with `--stdin-filename <PATH>` so diagnostics, config discovery,
  and filtering behave as if the path were on disk.
- Suppress rules inline with `# ryl disable`/`enable`/`disable-line`, or a first-line
  `# ryl disable-file`; a `# ryl` directive may share a line with other `#` comments.
- Formatter-only own-line `# ryl format-ignore` protects the following YAML node;
  `# ryl format-disable` / `# ryl format-enable` protect a region. Lint checks and
  lint fixes still apply. Legacy `yamllint` directives warn but remain supported;
  `--migrate-directives` converts active aliases.
- `--markdown` lints YAML front matter and fenced `yaml`/`yml` blocks in Markdown.

## Full documentation

- Agent guide: <https://ryl-docs.pages.dev/using-ryl-with-ai-agents/>
- Quick start: <https://ryl-docs.pages.dev/getting-started/quickstart/>
- Migrating from yamllint: <https://ryl-docs.pages.dev/getting-started/migrating-from-yamllint/>
- Output formats: <https://ryl-docs.pages.dev/output-formats/>
- Rules: <https://ryl-docs.pages.dev/rules/>
