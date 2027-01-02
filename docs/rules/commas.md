# commas

## What this rule does

Controls the number of spaces before and after commas (`,`) in flow
mappings and flow sequences.
For a comma that starts a line, only the spaces after it are checked. An unquoted
`{{ … }}` template without a `:` is skipped.

## Why this matters

- **Readability.** `[1, 2, 3]` is easier to scan than `[1,2 ,  3]`.
- **Consistent diffs.** Normalising comma spacing prevents whitespace-only
  diffs.

## Configuration

```toml
[lint.rules.commas]
level = "error"
max-spaces-before = 0
min-spaces-after = 1
max-spaces-after = 1
```

| Option | Default | Description |
| :--- | :--- | :--- |
| `max-spaces-before` | `0` | Maximum spaces before the comma. Use `-1` to disable. The one space YAML requires after a `?` with no key, as in `[? , a]`, is always allowed. |
| `min-spaces-after` | `1` | Minimum spaces after the comma. |
| `max-spaces-after` | `1` | Maximum spaces after the comma. Use `-1` to disable. |

## Examples

### :white_check_mark: Allowed (defaults)

```yaml
list: [10, 20, 30, {x: 1, y: 2}]
```

### :x: Reported (defaults)

```yaml
list: [10, 20 ,30,   {x: 1,   y: 2}]
```

### :wrench: After `ryl check --fix`

```yaml
list: [10, 20, 30, {x: 1, y: 2}]
```

## Automatic fixing

`ryl check --fix` normalises whitespace around commas to satisfy the configured
limits, leaving the spacing after a comma as it is when `min-spaces-after` exceeds
`max-spaces-after`. Before a closing bracket, the `brackets` or `braces` spacing wins;
where it contradicts these limits (yamllint's defaults on `[a,]`), the fix drops the
trailing comma. Disable with:

```toml
[lint]
fixable = ["ALL"]
unfixable = ["commas"]
```

`ryl format` writes no space before a comma and one after. It conflicts with a `min-spaces-after` above 1 or `max-spaces-after = 0`; see [Conflicting lint rules](../formatter.md#conflicting-lint-rules).

## Related rules

- [`braces`](braces.md) and [`brackets`](brackets.md) &mdash; spacing
  inside the flow delimiters themselves.
- [`colons`](colons.md) &mdash; the analogous rule for mapping colons.
