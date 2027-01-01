# indentation

## What this rule does

Enforces consistent indentation throughout the document. Specifically:

- The indent width used by block mappings and block sequences.
- Whether block sequence items are indented under their parent key or
  start at the same column.
- Optionally, the indentation of content inside multi-line block scalars.

## Why this matters

- **Mixed indents cause parse surprises.** YAML's whitespace sensitivity
  means inconsistent indents can change which key a value belongs to.
- **Cross-tool diffing.** Editors with different default tab widths can
  silently introduce mixed indentation; the rule catches drift early.
- **Convention.** Most projects settle on either 2- or 4-space indents;
  pinning the width prevents new files from drifting.

## Configuration

```toml
[lint.rules.indentation]
level = "error"
spaces = "consistent"
indent-sequences = true
check-multi-line-strings = false
```

| Option | Default | Description |
| :--- | :--- | :--- |
| `spaces` | top-level `indent-width` if set, else `"consistent"` | An integer such as `2` for a fixed indent width, or `"consistent"` to lock the rest of the file to the first indent that is deeper than its parent. A closing bracket sets no width, nor does an entry of a flow collection opened after a `-` or `?` and another indicator, as in `- key: [`. |
| `indent-sequences` | `true` | `true`, `false`, `"whatever"`, or `"consistent"`. Whether block sequence items are indented under the parent key. |
| `check-multi-line-strings` | `false` | When `true`, apply indent checks inside block scalars and multi-line flow strings. |

## Examples

### :white_check_mark: Allowed (with `spaces = 2`, `indent-sequences = true`)

```yaml
parent:
  list:
    - item one
    - item two
```

### :x: Reported (with `spaces = 2`, `indent-sequences = true`)

```yaml
parent:
  list:
  - item one
  - item two
```

### :white_check_mark: Allowed (with `indent-sequences = false`)

```yaml
parent:
  list:
  - item one
  - item two
```

### :x: Reported (with `spaces = 2`)

```yaml
parent:
   over-indented: value
```

## Automatic fixing

`ryl check --fix` does not fix this rule; indentation changes can shift values into
different parents.

`ryl format` re-indents each block level to the top-level `indent-width`, or without it
to width 2 (see [Configuration](../formatter.md#configuration)),
with block sequences indented past their key unless `[format] indent-sequences = false`.
Block scalar bodies, continuation lines and comments move with the line they belong to,
and lines inside a flow collection go where this rule expects them. A tab after the
content indentation of a literal or folded scalar moves with the body. The formatter
reports and keeps a document's indentation when moving a line would move a tab in its
indentation or change what the document parses to. `ryl format --check` and `--diff` then
[exit `1`](../formatter.md#exit-codes). When a tab is the cause, one
report sits at the tab and names it. A tab in a document that needs no re-indenting
is not reported, and an inline `disable` for this rule leaves a refusal unreported.
A document with root text such as ` --- x` is left indented and reported too, since at
column 0 that text is a document marker.

## Related rules

- [`hyphens`](hyphens.md) &mdash; spacing between `-` and the sequence
  item value.
- [`comments-indentation`](comments-indentation.md) &mdash; standalone
  comments must follow the same indent as the next line.
