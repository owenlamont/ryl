# Migrating from Biome

Biome formats YAML since 2.6.2. Import its settings first (a successful import exits
`0`; inspect warnings):

```bash
ryl --migrate-configs --migrate-from biome --migrate-stdout
ryl --migrate-configs --migrate-from biome --migrate-write
```

Follow [After migrating](migrating-from-formatters.md#after-migrating) to verify
formatting and update CI. Run `ryl format .` to write changes and
`ryl format --check .` in CI; keep Biome for other file types.

Without `--migrate-from biome`, a Biome configuration is imported only when the file
itself has a `yaml` section and leaves YAML formatting enabled, since most Biome
configurations exist for other languages.

Everything below was checked against Biome 2.6.11.

## Manual configuration

Biome's defaults for YAML:

```toml
# .ryl.toml
indent-width = 2
line-length = 80

[format]
quote-style = "double"
keep-quotes = true
brace-spacing = true
comment-spacing = 1
comment-starting-space = "preserve"
max-blank-lines = 1
sequence-expand = "auto"
mapping-expand = "auto"
property-order = "tag-first"
```

Biome writes a node's tag before its anchor (`!!str &a value`), as Prettier did
before 3.10.

## Option mapping

A `yaml.formatter` setting overrides the same setting under `formatter`.

| Biome option (default) | ryl equivalent |
| --- | --- |
| `indentWidth: 2` | top-level `indent-width`; `0` warns and keeps ryl's default |
| `lineWidth: 80` | top-level `line-length` |
| `lineEnding: "lf"` | `[format] line-ending`: `"lf"`, `"cr-lf"`, or `"native"` for `"auto"`; `"cr"` warns and uses LF |
| `yaml.formatter.quoteStyle: "double"` | `[format] quote-style` |
| `bracketSpacing` unset or `false` | `[format] brace-spacing`; `true` warns, see [flow sequences](#flow-sequences) |
| `enabled: false`, at the root or in an override covering every YAML file | Nothing is imported |
| `trailingNewline: false` | Warns: ryl always ends a file with a newline |
| `useEditorconfig: true` | Warns: EditorConfig is not read |
| `indentStyle`, `expand`, `delimiterSpacing` | Ignored: none changes Biome's YAML output |

## File selection

| Biome setting | Import |
| --- | --- |
| `files.includes` or `formatter.includes` of `"**"` then negated paths | Top-level `exclude`, anchored to the configuration directory; `ryl check` skips those files too |
| Any other `includes` | Warns; nothing is excluded |
| `overrides` covering every YAML file, such as `["**/*.yml", "**/*.yaml"]` | Their settings are imported, the last override winning |
| `overrides` covering some YAML files | Warns; the override is not imported. `*.yaml` covers only the configuration's own directory |
| `vcs` | ryl always honours `.gitignore`; warns unless `enabled` and `useIgnoreFile` are both `true`, since Biome then formats ignored files |
| `linter` and other languages' sections | One warning naming the sections left out |

A negated path with a leading `/` or `./`, a trailing `/`, or characters other than
letters, digits, `_`, `-`, `.`, `/` and `*` is not imported, because Biome and
gitignore read it differently.

## Configuration files

`biome.json`, `biome.jsonc`, `.biome.json` and `.biome.jsonc` are read in that order;
only `.jsonc` files may hold comments and trailing commas.

Local `extends` files are merged in order: a later entry overrides an earlier one, and
the extending file overrides both. `"extends": "//"` and packages skip the source with
a hint to flatten it. A nested configuration with `"root": false` and no `extends` is
imported alone, as Biome applies it, with a warning.

## Deliberate differences

### Flow sequences

`bracketSpacing: true` also pads flow sequences in Biome (`[ 1, 2 ]`). ryl writes
`[1, 2]`.

With `sequence-expand = "auto"`, a comment after a wrapped flow sequence stays on the
`[` line, where Biome moves it after the `]`. In a sequence entry (`- [`) and before a
trailing comment, ryl indents the entries two columns past the start of the line and the
`]` one, where Biome indents them four and two.

### Block scalars in sequences

ryl indents a block scalar under `- |` four columns past the dash. Biome uses two.

### Explicit keys

Biome rewrites `? key` followed by `: value` as `key: value`. ryl keeps the explicit
form.

### Suppression comments

`# biome-ignore format: <reason>` and `# biome-ignore-all format: <reason>` are not
converted. Replace them with [`# ryl format-ignore`](../directives.md) by hand.

### Invalid YAML

Biome refuses a file with a syntax error. `ryl format` repairs input whose intent is
clear, such as a flow collection closed at a shallower indent.
