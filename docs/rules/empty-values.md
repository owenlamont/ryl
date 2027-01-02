# empty-values

## What this rule does

Reports keys whose value is missing (empty), separately for block
mappings, flow mappings, and block sequences. An unquoted `{{ … }}` template without a
`:` is skipped. With `forbid-empty-keys`, also reports mapping entries that have no key.

## Why this matters

- **Accidental nulls.** A key without a value parses as `null`, which is
  often unintentional and can mask typos in the value.
- **Schema validation.** Some downstream consumers treat missing values
  differently from explicit `null`, leading to surprising bugs.
- **Lost names.** An entry without a key, such as `: value`, is valid YAML whose
  key is `null`, usually because its name was deleted or forgotten.

## Configuration

```toml
[lint.rules.empty-values]
level = "error"
forbid-in-block-mappings = true
forbid-in-flow-mappings = true
forbid-in-block-sequences = true
forbid-empty-keys = false
```

| Option | Default | Description |
| :--- | :--- | :--- |
| `forbid-in-block-mappings` | `true` | Forbid empty values in block-style mappings. |
| `forbid-in-flow-mappings` | `true` | Forbid empty values in flow-style mappings. |
| `forbid-in-block-sequences` | `true` | Forbid empty list items in block-style sequences. |
| `forbid-empty-keys` | `false` | Forbid entries with no key, in block and flow mappings (ryl-only; TOML config only). |

`forbid-empty-keys` is configured in TOML only; YAML config rejects it. A key that is
only a tag or an anchor counts as empty; `""`, `~`, `null` and an alias do not.

## Examples

### :white_check_mark: Allowed

```yaml
---
some-key: value
explicit-null: null
template: {{ name }}
```

### :x: Reported (with `forbid-in-block-mappings = true`)

```yaml
---
some-key:
other-key: value
```

### :x: Reported (with `forbid-in-flow-mappings = true`)

```yaml
---
inline: {first: 1, second: }
```

### :x: Reported (with `forbid-in-block-sequences = true`)

```yaml
---
items:
  -
  - value
```

### :x: Reported (with `forbid-empty-keys = true`)

```yaml
---
: value
flow: {: value}
!!str : tag only
&a : anchor only
```

### :white_check_mark: Allowed (with `forbid-empty-keys = true`)

```yaml
---
"": value
~: other
```

## Automatic fixing

This rule does not auto-fix; supplying a key or a value (including an
explicit `null`) is a content change that requires intent from the author.

## Related rules

- [`truthy`](truthy.md) &mdash; complementary rule for ambiguous bareword
  values.
- [`quoted-strings`](quoted-strings.md) &mdash; controls quoting of
  values, including the literal string `"null"`.
