# sequence-ordering

## What this rule does

Requires the arrays you name to be in text order, or in order of one key's text.
It is off until you give it at least one `orders` entry, and it never looks at an
array no entry selects.

!!! warning "Sequence order is data"

    YAML keeps the order of a sequence, so sorting one changes what the file loads as.
    Name only arrays whose order carries no meaning, such as a word list. Leave out
    steps, arguments, search paths, and anything else where position matters.

## Why this matters

- **Predictable diffs.** New entries land in one place, so two branches that add
  different entries conflict less often.
- **Reviewability.** A sorted list makes a missing or repeated entry easy to spot.

## Configuration

This is a ryl-only rule, configured in TOML:

```toml
[lint.rules.sequence-ordering]
level = "error"

[[lint.rules.sequence-ordering.orders]]
files = ["cspell.yaml"]
path = "$.words"

[[lint.rules.sequence-ordering.orders]]
path = "$.users"
by = "id"
```

| Field | Description |
| :--- | :--- |
| `files` | Optional globs, matched like [`key-ordering`'s](key-ordering.md#custom-orders). Without it, the entry applies to every file and to stdin. |
| `path` | The arrays to sort, as a JSONPath subset: `$` (each document's root), `.name`, `['name']`, and `[*]` or `.*` (any key or sequence item). |
| `by` | Sort mappings by the text of this key. Without it, every item must be a plain or quoted value or a block scalar. |

Where several entries match one array, the first wins.

Enabling the rule by name without `orders` is a config error. `ALL` skips the rule until
`orders` exist.

## Examples

With the configuration above:

### :white_check_mark: Allowed

```yaml
words:
  - Zensical
  - lychee
  - rumdl
```

### :x: Reported

```yaml
words:
  # The formatter this repository uses.
  - rumdl
  - Zensical
  - lychee  # link checker
```

```text
cspell.yaml
  4:3       error    wrong ordering of entry "Zensical" in sequence  (sequence-ordering)
  5:3       error    wrong ordering of entry "lychee" in sequence  (sequence-ordering)
```

## How entries compare

Entries compare as text, whatever their type, so `10` sorts before `9`. Quotes and
escapes don't count, and an empty item sorts first. The order is by codepoint, which puts
uppercase before lowercase. A non-C/POSIX `locale` compares case- and
accent-normalized text instead, as in [`key-ordering`](key-ordering.md).

An array with an entry that cannot be compared is reported once, with the reason: a
mapping or nested array among plain values, an alias, or an item whose `by` key is
missing, repeated, tagged, or anything but a plain or quoted value. So is an item that
uses an alias as a key, though a merge (`<<: *base`) is fine.

## Automatic fixing

`ryl check --fix` sorts each selected block array, nested ones included. The example above
becomes:

```yaml
words:
  - Zensical
  - lychee  # link checker
  # The formatter this repository uses.
  - rumdl
```

Comments move with their entry as they do in
[`key-ordering`](key-ordering.md#automatic-fixing). Blank lines and a line-1 `#!` shebang
or `#cloud-config` header stay where they are.
Equal entries keep their relative order, and duplicates are never removed.
`ryl format` never sorts.

Where a fix could change anything else, the array stays as written and the finding ends
with `not sorted automatically: <reason>`. That covers:

- a flow array (`[b, a]`), or one that has a tag other than `!!seq`, is part of a key, or
  starts on the line of a `:` indicator;
- an entry with a tag;
- an array under a merge key (`<<`) or inside an anchored node, whose order can change
  values elsewhere;
- an own-line comment between two entries that attaches to neither;
- an entry that would carry its leading comment onto a `- ` line;
- a file-level comment, such as `# ryl disable-file`, or a shebang or
  `#cloud-config` line, that would move to the first line;
- a schema modeline inside the array, while the [`schema`](schema.md) rule's `directives`
  option is on;
- an alias that would move before its anchor, or two definitions of one anchor name that
  would swap;
- an entry ending in a keep-chomping (`|+`, `>+`) block scalar;
- a block scalar that would move while an entry is followed by a blank line holding spaces
  or tabs, or by a comment indented with a tab, which could change its value or make the
  file invalid;
- an own-line ytt `#@` directive inside the array;
- a `# ryl disable`/`enable` directive inside it, or `sequence-ordering` disabled on any of
  its lines;
- any array in a file with an undeclared alias;
- a sorted result that would load as anything but the same entries in the new order.

To report without sorting, add `unfixable = ["sequence-ordering"]` to the `[lint]` table.

## Related rules

- [`key-ordering`](key-ordering.md) &mdash; the order of mapping keys, which carries no
  meaning in YAML.
