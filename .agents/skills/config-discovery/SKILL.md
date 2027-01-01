---
name: config-discovery
description: >-
  Use when changing where ryl looks for configuration, the precedence between
  sources, or the explicit-opt-in rule that makes an unconfigured run exit 2.
  Covers `-d`/`-c`/project/`YAMLLINT_CONFIG_FILE`/user-global ordering, the
  TOML-first candidate walk, and the two stricter-than-yamllint exits.
---

# Config Discovery

TOML `[lint] strict` defaults to false. `--strict`/`--no-strict` override the config
and conflict with each other. Strict mode uses the same run-level configuration as
`[output]` (`cli::inputs::run_config`), rather than combining per-file values.

## Precedence

`config::discover_config_with`, high→low: `-d` (inline TOML when `is_inline_toml`, else
YAML) > `-c` (file: TOML/YAML by extension) > project config > `YAMLLINT_CONFIG_FILE` >
user-global. Precedence diagram in `docs/getting-started/quickstart.md`.

`-d`/`-c`/a present `YAMLLINT_CONFIG_FILE` trigger run-wide resolution
(`cli::inputs::build_global_cfg`); otherwise project + user-global discovery is per file
(`cli_support::resolve_ctx`), so a monorepo gets a config per subtree. `ConfigCache`
caches by directory and project configs by file path, so directories sharing one project
config load it once and share one `Arc`. A user-global config is based at each file's own
folder, yet loads once per run with `ANY_FOLDER` as its base, and each folder gets its own
`base_dir`. It loads per folder only where it reads files relative to the folder
(`extends`, ignore files, local schemas) or has a path glob that `..` leads out of it. So
code must take the base from `ResolvedConfig`, never keep one in the config. Run-wide
resolution still applies the full precedence, so a project config found from the inputs
precedes the env config.

## Candidate walk

Project candidates run every ancestor to `HOME`, TOML-first
(`TOML_PROJECT_CONFIG_CANDIDATES`: `.ryl.toml` > `ryl.toml` > `.config/.ryl.toml` >
`.config/ryl.toml` > `pyproject.toml [tool.ryl]`) across every ancestor first, then
`.yamllint*` in a separate full ancestor walk (`find_first_yaml_candidate`), so any TOML
config up-tree outranks even a nearer `.yamllint`.

`.config/` is TOML-only and anchors path globs/`exclude-from-file` at its parent
(`config_base_dir`, #218). `YAMLLINT_CONFIG_FILE` is yamllint-only: a `.toml` target
errors (exit 2) before the existence check (`try_env_config_core`, #332); use
`-c`/`-d`/project discovery for ryl TOML. User-global: ryl-native
`<config-dir>/ryl/.ryl.toml` or `ryl.toml`, then yamllint `<config-dir>/yamllint/config`.

## Notices and deprecated TOML keys

`ConfigContext::notices` are stderr warnings, silenced by `--no-warnings` and shown in the
LSP via `window/showMessage`. `finalize_context` adds one per deprecated TOML key
(`config_schema::DEPRECATED_TOML_KEYS`, read by `TomlConfig::deprecated_keys`, which
`--migrate-configs`/`--migrate-user-config` also use to pick the TOML files they rewrite
in place; the warning names whichever of the two applies to its file).
`TomlConfig::merged_lint` resolves each `[lint]` key and `merged_exclude` the top-level
`exclude`/`exclude-from-file`, the current spelling winning over the deprecated one; a
new deprecated key needs a row in the table, a pair in `deprecated_keys`, and a line in
one of the two. The legacy YAML config stays flat and keeps yamllint's `ignore`.

Every yamllint YAML config source adds one notice from its `LEGACY_YAML_SOURCES` row
(`legacy_yaml_notice`): `ctx_from_config_path_core` for project/`-c`/env by its
`LegacyYamlSource` origin, and the `-d` and yamllint user-global loaders directly. YAML
parsing lives in `config::legacy_yaml`, whose `load` is the migrator's only reader.

The top-level `line-length`/`indent-width` are TOML-only and never deprecated: an
explicit `[lint.rules.<rule>]` option beats them, and they beat the rule's built-in
default (`indentation.spaces` stays `consistent` when `indent-width` is unset).
`target-version` is TOML-only too; rules read it through `YamlLintConfig::target_version`
(default `"1.1"`), and a document's `%YAML` directive overrides it (`yaml_version::Readers`).

## Nothing is enabled implicitly

ryl never enables a rule that wasn't explicitly turned on (no "default-on" rules). Two
cases exit `2`, both stricter than yamllint:

- **No config found anywhere** — resolution falls back to an *empty* config
  (`ConfigContext::config_found == false`), not the `default` preset; reports
  `cli::inputs::NO_CONFIG_ERROR`. yamllint lints with `extends: default`.
- **A resolved config that enables no rules** — `rules: {}`, empty
  `[lint.rules]`/`[tool.ryl.lint.rules]`, a `[files]`-only TOML config, or one
  disabling everything; reports `cli::inputs::NO_RULES_ENABLED_ERROR`. yamllint silently
  lints nothing.

`ryl init --preset NAME` writes a standalone TOML config: `default`, `relaxed`,
`ansible`, `cloudformation` (including SAM), `home-assistant`, `kubernetes`
(including Kustomize), `github-actions`, `compose`, `helm` (values.yaml and
Chart.yaml only), or `gitlab-ci`. Ecosystem presets are not YAML `extends:` names.

Both via `YamlLintConfig::enables_any_rule`; `cli::inputs::no_rules_error(config_found)`
picks the message. The `default`/`relaxed`/`empty` presets stay available via `extends:`
(deprecated YAML only); missing-config errors suggest `ryl init` to write a TOML preset,
while empty-config errors suggest enabling a rule in the existing configuration.
Both suggest `--enable ALL`. Migration actions (`--migrate-configs`, `--migrate-user-config`,
`--migrate-directives`) and `--list-files` are exempt.

Formatter source configurations are read only by explicit migration actions;
they do not participate in normal ryl configuration resolution. Comment conversion
can run independently of config import and an existing native config.

`--enable <RULES>` counts as explicitly turning rules on: `CliConfigFlags::apply` runs
`YamlLintConfig::restrict_rules` on every resolved config (global, per-file before
caching, stdin), including the empty no-config fallback. `--disable` then removes
named rules (or `ALL`); an emptied explicit selection reports the no-rules error,
even without a config. Both flags reject unknown IDs; only `--enable` is repeatable.
`--exclude` replaces the resolved exclusions, including `exclude-from-file`, with
comma-separated gitignore-style globs rooted at cwd, independently of config location.
