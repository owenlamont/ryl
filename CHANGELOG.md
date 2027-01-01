# Changelog

Release dates below use the GitHub release publication date in UTC. Historical entries
summarize user-visible changes from the tagged commits and published release records.

## Unreleased

## v0.32.0

### Breaking changes

- A `# ryl disable-line rule:new-lines` comment no longer protects a single line's ending.
  `new-lines` is now decided once for the file. A directive that covers any line up to the
  first key or value keeps every ending, in `ryl check`, `check --fix` and `ryl format`.
  One further down keeps none, where it used to leave a file with mixed endings.
  `# ryl format-disable` regions still keep theirs in `ryl format`.
  ([#1062](https://github.com/owenlamont/ryl/issues/1062))
- A `path` under `[output]`, or a `cache-dir`, set in a `-c` or project config must stay
  inside that config's folder (the project root for a config under `.config/`), with no
  symlink or version control folder on the way, and not be a device, pipe or socket.
  Anything else exits 2. A report path still resolves against the current directory, so
  `ryl check proj` and `ryl check -c proj/ryl.toml proj` now exit 2 when `proj` sets one.
  Run ryl from inside the config's folder, or use `--output-format` with
  `--output-file`. The command-line options, `RYL_CACHE_DIR` and your user-global config
  can still write anywhere.
- `ryl check` rejects a tab that indents the line after a block scalar's text, such as a
  line of only tabs between a `run: |` block and the next key. Other YAML parsers reject
  it too. `ryl format` and `ryl check --fix` remove the tab. A tab indented as far as the
  text stays valid, and so does one with only comments between it and the document's end.
- `ryl check` rejects a `{` or `[` directly after an anchor name, as in `k: &x{a: 1}`.
  YAML needs a space between them.
- `ryl check` rejects a block sequence or mapping on the line of a `:` that has no key,
  as in `: - b`. `? a` followed by `: - b` stays valid.
- After a `?` key, a `:` at the key's column is its value indicator even with no space
  after it: `? a` followed by `:x: 1` gives `a` the mapping `x: 1`, where ryl read a
  second key `:x`. Anything else straight after that `:`, as in `:{a: 1}`, is the
  syntax error `a space is missing after ':'`.

### Added

- `ryl server` completes mapping keys and values from prepared JSON Schemas, including
  in incomplete YAML and embedded Markdown.
  ([#1057](https://github.com/owenlamont/ryl/issues/1057))
- `--schema-store` on `ryl check` and `ryl server`, or `RYL_SCHEMA_STORE=1`, looks up a
  schema for well-known YAML files by file name. It is off by default.
  ([#1058](https://github.com/owenlamont/ryl/issues/1058))
- `ryl check --output-format sarif` and `[output.sarif]` write SARIF 2.1.0 reports for
  GitHub code scanning and other SARIF consumers.
  ([#1089](https://github.com/owenlamont/ryl/issues/1089))
- The TOML-only `sequence-ordering` rule reports, and with `--fix` sorts, the arrays you
  name under `orders`, by their text or by one key of each mapping. It is off without
  `orders`, `ALL` included, since the order of a YAML sequence is data.
  ([#986](https://github.com/owenlamont/ryl/issues/986))
- The TOML-only `forbid-empty-keys` option of `empty-values` reports mapping entries with
  no key, such as `: value`. It is off by default.
  ([#1017](https://github.com/owenlamont/ryl/issues/1017))
- A MegaLinter plugin runs `ryl check` and `ryl format`, with fixes.
  ([#1061](https://github.com/owenlamont/ryl/issues/1061))
- Each release carries a signed [packslip](https://packslip.dev/), which lists ryl's
  binaries, shell completions and Agent Skill for installers such as mise. The
  installation docs now cover mise.
  ([#1076](https://github.com/owenlamont/ryl/issues/1076))

### Changed

- File and cache handling is hardened. These changes are visible:
  - Cached results now need a private key that ryl creates in your user cache folder.
    Results from another machine or CI job are recomputed, and some setups run without a
    cache; the quickstart's Caching section lists them.
  - Configs, the files they name and imported formatter configs must be regular files of
    at most 4 MiB each. Schemas keep their own size limit, and `-c` still accepts a pipe.
  - YAML configs may copy at most 4 MiB of data through anchors, aliases and tags. The
    limit was 1,000,000 nodes, counting aliases only.
  - A config over any of these limits exits 2 too: 4 MiB across its ignore files, 16 KiB
    per path glob, 5,000 path globs, 50,000 ignore and `[files]` patterns, 384 KiB of
    pattern text in total, 1 MiB per compiled regex and 100 regexes. The quickstart's
    Configuration limits section says what each one counts.
  - A `.gitignore`, `.ignore` or `.git/info/exclude` that is a device or pipe exits 2.
  - Ignore patterns or `[files]` globs too large to compile exit 2, as does a path glob
    with a `..` inside braces that leaves them unbalanced, such as `{a/../b}`.
  - Building ryl uses the `getrandom` crate directly.
- `check` and `check --fix` are faster with `key-ordering` `ignored-keys`, as are `check
  --fix` and `format` with the `quoted-strings` `extra-*` lists: each regex compiles once
  per config instead of once per file, and files share its match cache.
- `ryl format` is faster and uses less memory on large files.
  ([#1014](https://github.com/owenlamont/ryl/issues/1014),
  [#1044](https://github.com/owenlamont/ryl/issues/1044))
- Building ryl from source needs Rust 1.101 or newer, up from 1.100.1.
  ([#1021](https://github.com/owenlamont/ryl/issues/1021))
- Release builds now remap Rust source paths instead of recording where they were built.
  ([#1021](https://github.com/owenlamont/ryl/issues/1021))
- ryl repairs files with thousands of flow `?` keys missing a space, such as `[?,?,b]`,
  in linear time.
- `ryl format` lays out a flow collection with thousands of multi-line quoted scalars in
  linear time.
- `ryl check` and `ryl server` report the findings on the lines above a syntax error,
  then the error. They reported only the error.
  ([#1106](https://github.com/owenlamont/ryl/issues/1106))

### Fixed

- `ryl --migrate-configs` reads `line_ending` in yamlfmt's `formatter` table, which wins
  over the top-level one. It only read the top-level one.
- `ryl --migrate-configs` warns that it leaves out Biome's `files.maxSize` and yamlfix's
  `allow_duplicate_keys = true`. It dropped both without a warning.
- `ryl check --fix` with `new-lines` gives every line ending the configured style again,
  also where only a later line has another one. Since v0.29.0 it left such a file mixed
  unless another rule had something to fix.
- `ryl check --fix` and `ryl format` no longer lengthen a key past YAML's limit of 1,024
  characters, which made the file invalid. `--fix` could with `quoted-strings` and
  `check-keys = true`, and both could by adding spaces inside a key such as `[a,b]`.
  Where added spaces would, the file stays as it was and a notice gives the key's line
  and column.
- `ryl format` no longer loses a list or mapping below a comment that ends in a space or
  tab. With `sequence-style = "flow"` or `mapping-style = "flow"`, it joined the
  collection onto the comment, which **changed the file's values**.
- `ryl format` settles in one run where `mapping-style = "flow"` or
  `sequence-style = "flow"` joins a collection holding a line that a tab indents, such
  as `j:\n a:\n  \tw\n`, and the other style expands a flow collection in the same
  document. It needed a second run for the expansion.
- `ryl format` settles in one run on a `|` block scalar whose only lines are blank and
  end in a line of tabs. It needed two.
- `ryl check --fix` and `ryl format` leave a file unchanged when it ends in a line of
  only tabs below a blank block scalar with extra spaces, such as `- |-\n  \n\t\n`. They
  dropped the spaces, which **changed the scalar's value**.
- `ryl check --fix` keeps lines of only tabs that end a file below a `|` block scalar
  with no text, such as `a: |\n\t\n\t\n`, unless `empty-lines` removes them. `ryl format`
  keeps them where a `# ryl disable rule:empty-lines` comment covers them. Emptying them
  added a line break, which **changed the scalar's value**.
- `ryl check --fix` and `ryl format` keep a line of only tabs that ends a block scalar
  when an indented comment follows. Removing the tab turned the comment into text, which
  **changed the scalar's value**.
- `ryl check` no longer downloads the remote schemas a config lists when `--disable schema`,
  or an `--enable` list without `schema`, turns the rule off. A missing or invalid local
  schema file still exits 2.
- `ryl check --no-cache` downloads each remote schema once in a run, however many files
  use it. It used to download a listed schema twice and, with `directives = true`, again
  for every file, so a run over more than about 60 files stopped at the request limit.
- With `directives = true`, `ryl check` loads the schemas a config lists once, not again
  for every file.
- Schema hover reads a referenced schema by that schema's own draft, as validation does,
  and starts at the part of a schema that a `$schema` comment selects.
- `ryl check` repeats the warning about old `# yamllint` comments when it uses a cached
  result and the `schema` rule reads schema comments or looks schemas up. It printed the
  warning only on the first run.
- `ryl check` names the command that repairs a syntax error wherever one can, such as a
  tab that starts a line inside `{ }`. It named none there, though `ryl format` and
  `ryl check --fix` repaired the file.
- `ryl format --check` and `--diff` report what a write would refuse to change. They
  could fail over a tab that `ryl format` fixes, and pass an unevenly indented Markdown
  fence that it leaves unformatted. ([#1042](https://github.com/owenlamont/ryl/issues/1042))
- The `ryl format` warning about a `braces` or `brackets` conflict names the setting that
  clashes. With `forbid` set it could name `brace-spacing`, and with a flow style it could
  name `mapping-style` or `sequence-style` for a spacing clash.
- `ryl --migrate-configs` says how to quote plain strings when it imports yamlfix's
  `quote_basic_values`, and no longer says dprint's `forceSingle` and `forceDouble` quote
  them.
- JUnit and GitLab reports preserve literal backslashes in Unix filenames.
  ([#1089](https://github.com/owenlamont/ryl/issues/1089))
- `ryl format` removes a last line of spaces with no line break after an explicit key that
  has no value, such as `? x`, in one run. The first run left a blank line there.
- `ryl format` places a comment in one run when it sits above a lone `|` or `>`, between
  moved lines of a flow collection, after a trailing comma it removes, or after `...`. It
  needed a second run. It also formats a file with more than two spaces between such a
  comma and its comment. It left that file unchanged.
- `comments-indentation` accepts a comment aligned with an empty block scalar's `|` or `>`
  below it, as yamllint does, and reports one that is not.
- `dash-on-own-line = true` splits every nested dash of a line, as in `- ? - x: y`, in one
  run. It needed a run for each.
- `dash-on-own-line = false` joins nested dashes, as in `- ? - x: y`, in one run, also
  across blank lines that `max-blank-lines = 0` removes. It needed more runs.
- `dash-on-own-line = false` joins a mapping one column after its dash in one run when a
  `hyphens` directive covers only the mapping's line. It needed two at `indent-width = 4`.
- `ryl format` output passes `indentation` when the first indented line follows an open
  bracket in a nested item, such as `- - [` or `- key: [`. With `spaces = "consistent"`,
  such a line no longer sets the file's width, which `ryl check` often read as 4.
  ([#1062](https://github.com/owenlamont/ryl/issues/1062))
- With `dash-on-own-line = true`, `ryl format` no longer moves a mapping off the line
  that a `# ryl disable-line` comment above it covers. The first run applied the
  directive and the second did not.
  ([#1062](https://github.com/owenlamont/ryl/issues/1062))
- `ryl format` keeps the quotes on a string that starts with a `---` or `...` marker
  inside a flow collection, as in `['--- a', b]`. It removed them, in a second run if the
  string started a line. `quoted-strings` no longer reports them as redundant. A block
  collection holding such text without quotes stays block, as one holding `a, b` does.
  ([#1062](https://github.com/owenlamont/ryl/issues/1062))
- Removing `---` no longer drops an empty first document that has a comment, as in
  `---  # note` followed by another `---`. The file lost one document.
  ([#1062](https://github.com/owenlamont/ryl/issues/1062))
- With `document-start = "remove"`, `ryl format` converts a collection that shares a line
  with `---`, as in `--- [a, b]`. It left the whole file unformatted without a message.
  It also removes a blank line after the marker in one run.
  ([#1062](https://github.com/owenlamont/ryl/issues/1062))
- `ryl format` with a `flow` style no longer joins a block collection onto a line whose
  `# ryl disable-line rule:quoted-strings` comment is above it. Three runs could give
  three different results.
  ([#1062](https://github.com/owenlamont/ryl/issues/1062))
- `ryl format` no longer moves the last line of a quoted string to the start of the line
  when the line starts with `#`, the string is in a flow collection and another collection
  is converted. The output was invalid YAML.
  ([#1062](https://github.com/owenlamont/ryl/issues/1062))
- `ryl format` writes one space, not two, after a comma that had none when it joins the
  quoted string that follows onto one line.
  ([#1062](https://github.com/owenlamont/ryl/issues/1062))
- `ryl format` folds long items in one run when converting their collection to block style
  moves a trailing directive comment onto the key's line. It needed a second run.
  ([#1062](https://github.com/owenlamont/ryl/issues/1062))
- `ryl format` no longer slows down sharply on a file with thousands of `# ryl disable`
  and `# ryl enable` comments.
  ([#1062](https://github.com/owenlamont/ryl/issues/1062))
- `ryl check --output-file` can write to a named pipe, `/dev/null`, or `/dev/stdout`
  when that is a pipe or a terminal. It failed or hung on each.
  ([#1072](https://github.com/owenlamont/ryl/issues/1072))
- `key-ordering --fix` no longer crashes on a mapping with an explicit key that has no
  text, such as `?` alone. ([#986](https://github.com/owenlamont/ryl/issues/986))
- `key-ordering --fix` no longer moves a comment to the first line where it would take
  effect there: `# ryl disable-file`, a shebang or `#cloud-config`.
  ([#986](https://github.com/owenlamont/ryl/issues/986))
- `key-ordering --fix` keeps a line-1 `#!` shebang or `#cloud-config` header on line one
  and sorts the entries below it. ([#986](https://github.com/owenlamont/ryl/issues/986))
- `key-ordering --fix` moves a comment indented with a tab together with the entry above
  it. ([#986](https://github.com/owenlamont/ryl/issues/986))
- `key-ordering --fix` refuses a mapping holding an empty `|+` or `>+` block scalar, as
  it does any other. ([#986](https://github.com/owenlamont/ryl/issues/986))
- A `key-ordering` `orders` path naming the key `~` no longer selects the mapping under
  an empty key. ([#986](https://github.com/owenlamont/ryl/issues/986))
- `key-ordering --fix` no longer changes values under a key that a later duplicate
  hides. It now sorts a mapping whose value ends in a bare `-`, is only an anchor or tag,
  or holds an explicit key with nothing after its own `:`.
  ([#986](https://github.com/owenlamont/ryl/issues/986))
- `key-ordering --fix` refuses a sort that moves a block scalar when an entry sits
  beside a blank line holding spaces or tabs, or a comment indented with a tab. The sort
  could change the scalar or make the file invalid.
  ([#986](https://github.com/owenlamont/ryl/issues/986))
- `key-ordering --fix` reorders entries that use the same anchor, when no definition of
  that anchor's name lies between them.
  ([#1026](https://github.com/owenlamont/ryl/issues/1026))
- `key-ordering` and `key-duplicates` report a key with no text at its `?`, not at the
  next token, which could be in the next document.
  ([#1027](https://github.com/owenlamont/ryl/issues/1027),
  [#1033](https://github.com/owenlamont/ryl/issues/1033))
- `braces` and `commas` look for the end of an unquoted `{{ … }}` template at its own
  `}}`, so flow mappings such as `{{a}, b}` are checked. Checking a long line of them takes
  much less time, as does `empty-values` with many findings on one line.
- `empty-values` no longer reports a block scalar without content, such as `a: |`, whose
  value is an empty string. The finding was on the line below it.
- `empty-values` no longer reports an unquoted `{{ … }}` template without a `:`, which
  `braces` and `commas` already skip.
  ([#1107](https://github.com/owenlamont/ryl/issues/1107))
- `key-ordering --fix` sorts entries around a value that ends in a bare `:`.
  ([#1027](https://github.com/owenlamont/ryl/issues/1027))
- More than 1,024 consecutive comment lines before a nested block no longer make a valid
  file a syntax error. ([#1025](https://github.com/owenlamont/ryl/issues/1025))
- `ryl check` reports a syntax error that follows an alias to an undeclared anchor, such
  as a `- y` line after `k: *x`, instead of only the alias. `{*x: 2}` is now a syntax
  error too, since YAML reads the alias name as `x:`.
  ([#1023](https://github.com/owenlamont/ryl/issues/1023))
- Rules report findings after an alias to an undeclared anchor, later documents
  included. `--fix` and `ryl format` still leave such a file unchanged.
  ([#1034](https://github.com/owenlamont/ryl/issues/1034))
- `ryl format` re-indents a document in which a comment follows an empty block scalar,
  such as `- >+`, instead of refusing it as unsafe.
  ([#1036](https://github.com/owenlamont/ryl/issues/1036))
- `ryl format` with `sequence-expand` or `mapping-expand` set to `auto`, `always` or
  `never` keeps the `?` of flow entries such as `[? x]`. It dropped the `?`, which changed
  the value: `[? x]` holds a mapping with the key `x`, and `[x]` holds a string.
- `ryl format` no longer adds an empty entry after a flow pair with no value, as in
  `[a: , b]`, when an expand or `block` style setting rewrites the sequence.
- `ryl format` with `sequence-expand` or `mapping-expand` set to `auto` or `always`
  spreads a collection after a second `-`, as in `- - [a, b]`, and one with a trailing
  comment under the first key after a `-` or `?`, as in `- key: [a, b]  # note`. Both
  stayed on one line.
- `ryl format` with `mapping-style = "flow"` settles in one run when a nested flow mapping
  that is too wide ends in a key with no value, a comma and a line break. It needed two.
- `ryl format` lays out flow collections with empty keys or values, such as `[? ]` or
  `{a:,}`, in one run, and keeps a multi-line scalar indented when a collection near it
  is rewritten.
- `ryl format` places a closing bracket in one run when the trailing comma before it
  starts a line. It needed a second run.
- `ryl format` removes the space before a closing bracket after text that ends in a space
  and a `?`: `[ready ? ]` becomes `[ready ?]`.
- When `ryl format` converts one collection to block or flow style, it no longer
  misplaces a value continued under another list entry, or leaves that entry's dash on
  its own line. ([#1062](https://github.com/owenlamont/ryl/issues/1062))
- `key-duplicates` with `check-canonical` compares keys by their YAML 1.1 values in a
  `%YAML 1.1` document, so `0777` equals `511` there and not `777`.
  `forbid-merge-key-shadowing` compares the values it reports on the same way.
  ([#1059](https://github.com/owenlamont/ryl/issues/1059))
- `key-ordering --fix` no longer swaps two spellings of one key, which changed the value
  that wins, when they are equal only under `%YAML 1.1` (`yes` and `true`) or are
  integers past 64 bits. ([#1059](https://github.com/owenlamont/ryl/issues/1059))
- `ryl check` rejects a byte order mark in a plain scalar, block scalar or comment, as
  YAML requires. It stays valid in a quoted scalar and before a document.
  ([#1060](https://github.com/owenlamont/ryl/issues/1060))
- `ryl check` rejects a tab that starts a quoted scalar's continuation line in a
  sequence entry, where YAML needs a space first; it already did under a mapping key.
  `ryl format` and `--fix` repair it.
  ([#1060](https://github.com/owenlamont/ryl/issues/1060))
- `ryl format` and `ryl check --fix` no longer lose a blank line below a line that ends
  in a lone carriage return, which could change a block scalar's value.
  ([#1067](https://github.com/owenlamont/ryl/issues/1067))
- `ryl format` no longer writes invalid YAML for a flow collection opened on the same line
  as a `-` or `?` block, such as `- k: [`, whose contents it put no deeper than that
  block. `ryl check` no longer asks for that layout, and `--fix` and `ryl format` repair
  files already written that way.
  ([#1071](https://github.com/owenlamont/ryl/issues/1071))
- With `spaces = "consistent"`, `indentation` takes its width from the first line deeper
  than its parent. A flush value, such as `- b` under an explicit key's `:`, no longer
  sets it to 0 and asks for invalid YAML below. A closing bracket on its own line and a
  value on its `:` line no longer set it either. `spaces = 0` no longer flags every
  indented line, and takes its width the same way.
  ([#1071](https://github.com/owenlamont/ryl/issues/1071))
- `line-length` with `allow-non-breakable-inline-mappings` no longer exempts a long line
  that can be broken, such as `a: [b, c, d]`, `{a: 1, b: 2, c: 3}` or a key of several
  words with nothing after its `:`. It now exempts a line of JSON such as
  `"url": "https://example.com/a/long/path",`.
- `line-length` with `allow-non-breakable-inline-mappings` exempts a line whose unbreakable
  value is in a collection that a later line closes, such as
  `a: [{url: https://example.com/a/long/path`, as yamllint does.
- `ryl check` rejects a tab that indents a block mapping or sequence, as in `-\tk: v`, and
  a tab-only line inside a plain scalar. `ryl format` and `--fix` repair both.
  ([#1069](https://github.com/owenlamont/ryl/issues/1069))
- Adding `---` skips any document after the first that starts with two byte order marks,
  where it used to write invalid YAML. ([#1069](https://github.com/owenlamont/ryl/issues/1069))
- The indentation number of a block scalar at the root of a document counts from -1, as
  YAML 1.2 requires: `|2` indents its content by one space and `|1` by none. ryl read
  `|2` as two, so it dropped a leading space from the value, reported valid content at
  one space as a syntax error, and `ryl format` could remove a value's trailing spaces.
  ([#1063](https://github.com/owenlamont/ryl/issues/1063))
- `ryl format` no longer moves root text that starts with `---` or `...` to column 0,
  where it became a document marker and changed or broke the file. It reports such a
  document and leaves it indented.
  ([#1079](https://github.com/owenlamont/ryl/issues/1079))
- Removing `---` no longer loses a quoted root value that starts with `---` or `...`, as
  in `--- "--- a"`. ([#1079](https://github.com/owenlamont/ryl/issues/1079))
- Adding `---` no longer skips or misplaces the marker for a document whose first line is
  indented text starting with `...`.
  ([#1079](https://github.com/owenlamont/ryl/issues/1079))
- `ryl format` settles a double-quoted value such as `"---<tab>a"`, with a literal tab,
  in one run instead of two. ([#1079](https://github.com/owenlamont/ryl/issues/1079))
- A comment after an empty block scalar with an indentation number, such as `a: |4`, may
  be indented less than the scalar's content. ryl reported a syntax error and
  `ryl format` skipped the file.
  ([#1080](https://github.com/owenlamont/ryl/issues/1080))
- `ryl format` no longer moves a comment into the block scalar above it when the scalar
  has an indentation number and its first line is indented further, such as `a: |1` with
  text two spaces in. It reports such a document and leaves its indentation as it is.
  A block scalar now also moves with its key when `# ryl format-disable` is the next
  line, and `- - >7` with a blank body no longer needs a second run.
  ([#1085](https://github.com/owenlamont/ryl/issues/1085))
- A comment after a tab, below an empty block scalar such as `a: |`, is no longer a syntax
  error when nothing but comments follows it in the document.
  ([#1088](https://github.com/owenlamont/ryl/issues/1088))
- A rule's `ignore-from-file` in a YAML config replaces the rule's `ignore`, as in
  yamllint, also when one of them comes from `extends`. ryl ignored the paths in both.
- A rule set to `enable` in a YAML config keeps the level and options it gets from
  `extends`. `line-length: enable` over `extends: relaxed` went back to an error with
  default options, and `ryl --migrate-configs` wrote that to the TOML config.
- `ryl format` settles in one run on a flow entry with no value whose comma is on a
  line of its own, as in `[{a` above `,`. It needed two.
- `ryl format` keeps the indent of a continuation line that starts with a no-break
  space or another Unicode space. It moved the line to the first column, and the
  output was invalid YAML.
- `ryl format` moves a list item the same way whether its mapping is written `{a: 1}`
  or as a block, when a `# ryl format-disable` comment follows at the list's column.
  It moved only the block form. The comment keeps its column when the mapping is
  converted.
- `ryl format` writes the lines of a `# ryl format-disable` region once when it
  repairs a tab further down and joins a dash above the region. It wrote them twice.
- `ryl format` keeps a line of only tabs under a block scalar with no text where
  emptying it would add a line break to the value, as when a second blank line or an
  indented comment follows. It emptied the line. Where a comment below a block scalar
  moves left of the text, the tab line above it is emptied in the same run, not the
  next.
- `ryl format` places a whole-line comment in one run in a file with several
  documents, below a comment that `# ryl format-disable` holds, and beside a
  collection it converts. It needed two.
- `ryl format` re-indents a document that has a tab before a whole-line comment, and
  writes that comment's indent as spaces. It refused the document with "a tab indents
  this line".
- When `ryl format` repairs a file with several documents, a comment above `---` stays
  with the document it ends. A comment that `comments-indentation` is disabled for
  keeps its column below a block scalar.
- `ryl format` places the comments below a comment it may not move, because
  `comments-indentation` is disabled for it or `# ryl format-disable` covers it, in one
  run: level with the next line of content, or at the left margin where none follows.
  It could need two runs, and could leave them where `ryl check` reports them.
- `ryl format` turns an indented flow mapping at the root into block style in one run
  when a quoted key such as `"--- b"` would read as a document marker at the left
  margin: the key keeps its quotes. The first run left the mapping in flow style.
- `ryl format` re-indents a line that keeps a wide gap after `-` or `?`, because
  `hyphens` or `colons` is disabled there, in the run that changes a collection's style
  in the same file. It took a second run.
- Without `indent-width`, `ryl format` settles in one run when it rewrites the line
  that sets the file's width, such as the first broken line of a flow collection. It
  measured `line-length` with width 2 and indented with the file's width. A line that
  `# ryl format-disable` holds no longer sets the width.
- `ryl format` leaves a flow collection as written when spreading it, or converting it
  to block, would give its document an indent that differs from the file's, where a
  document that cannot be re-indented sets that width. A spread collection got its
  closing bracket at the first column, which is invalid YAML, and a converted one left
  its document reported as not re-indented. A flow mapping at the root whose block
  form could not be moved to the first column now stays flow, with a notice.
- `dash-on-own-line = false` joins a dash and its mapping with one space when a flow
  value in the mapping has a comma on a line of its own. It left extra spaces and
  needed a second run.
- `document-end` with `present: false` now also reports a `...` that ends no document,
  such as the second of two in a row.
- `trailing-spaces` reports trailing whitespace inside block scalars, as yamllint does.
  `--fix` and `ryl format` still keep whitespace that is part of a value, so its
  finding remains.
  ([#1111](https://github.com/owenlamont/ryl/issues/1111))

## v0.31.0

### Added

- The `schema` rule reads local JSON Schemas written in YAML (`.yaml` or `.yml`),
  including `$ref` between YAML and JSON files. Remote schemas must still be JSON.
  ([#997](https://github.com/owenlamont/ryl/pull/997))
- `ryl --migrate-configs --migrate-from biome` imports Biome's YAML formatter settings
  from `biome.json` or `biome.jsonc`, following local `extends` and applying `overrides`
  that cover every YAML file, and warns about each setting it cannot carry over.
  ([#1007](https://github.com/owenlamont/ryl/pull/1007),
  [#1012](https://github.com/owenlamont/ryl/pull/1012))
- `ryl format` and `ryl check --fix` repair a quoted scalar whose continuation line or
  closing quote is under-indented or indented with a tab, keeping its value. `ryl check`
  still reports the syntax error, and now names the repair. The repair is refused where
  such a line could be a mapping key, a sequence entry, a comment or a document marker.
  ([#988](https://github.com/owenlamont/ryl/issues/988))
- Each release attaches `install.sh` and `install.ps1`, which download, verify and
  install the standalone binary for your platform.
  ([#983](https://github.com/owenlamont/ryl/issues/983))
- `ryl self update` upgrades a ryl installed by those scripts. Other installs are
  refused with the upgrade command for their package manager.
  ([#983](https://github.com/owenlamont/ryl/issues/983))

### Changed

- `ryl format --check` and `--diff` exit `1` when a refusal leaves a document or
  Markdown region unformatted: what `ryl format` prints as a `not fixed` notice, or a
  Markdown fence-boundary refusal. Both modes report the refusal once, as its rule's
  finding in place of the stderr notice, and the summary counts such a file as
  `could not be formatted`. An `indentation` refusal caused by a tab sits at the tab
  and names it. CI that passed with such a notice now fails; rewrite the construct, or
  accept it with `# ryl format-ignore`. Plain `ryl format` still exits `0`.
  ([#993](https://github.com/owenlamont/ryl/issues/993))
- `ryl --migrate-configs --migrate-from prettier` leaves `[format] property-order` at
  `"preserve"` instead of writing `"tag-first"`: Prettier 3.10 keeps the source order
  of a node's anchor and tag. A config imported earlier changes only when re-imported.
  ([#1005](https://github.com/owenlamont/ryl/pull/1005))
- A local `.yaml` or `.yml` schema containing JSON is now read as YAML, which refuses
  duplicate keys, keys over 1,024 characters (quotes included) and integers beyond 64 bits.
  ([#997](https://github.com/owenlamont/ryl/pull/997))
- `ryl format` no longer slows quadratically on a file with many `-` lines whose
  trailing comment keeps their mapping beside the dash under `dash-on-own-line`
  (20,000 such lines with `fold-long-lines`: about a quarter of the work).
  ([#1010](https://github.com/owenlamont/ryl/pull/1010))
- Saving an approved schema origin from the language server waits up to 1 second for
  another ryl process that is writing the allowlist, instead of failing after 250 ms.
  If the lock is held that long, server exit and schema loads wait the same time.
  ([#1011](https://github.com/owenlamont/ryl/pull/1011))

### Fixed

- Regular expressions in config accept a literal `{` and an open lower bound (`{,3}`), as
  yamllint does. `extra-allowed: ["{|}"]` stopped `ryl check` and config migration.
  ([#1012](https://github.com/owenlamont/ryl/pull/1012))
- `[? : value]`, a flow-sequence entry with an empty explicit key, is no longer reported
  as a syntax error. ([#999](https://github.com/owenlamont/ryl/pull/999))
- A key or sequence entry followed by 97 to 1,024 consecutive comment lines is no longer
  reported as a syntax error. ([#1000](https://github.com/owenlamont/ryl/pull/1000))
- A top-level block scalar whose first line starts with a tab is no longer reported as a
  syntax error. ([#1001](https://github.com/owenlamont/ryl/pull/1001))
- `ryl format` and `ryl check --fix` no longer refuse a document for a tab when nothing
  in the document needs re-indenting, so a tab in a block scalar of an already formatted
  file draws no notice. ([#993](https://github.com/owenlamont/ryl/issues/993))
- A `disable` comment for `hyphens` silences the refusal for a mapping a comment keeps
  beside its `-`. ([#993](https://github.com/owenlamont/ryl/issues/993))

## v0.30.1

### Changed

- `ryl check` shares each resolved config across the files it governs instead of
  copying it per file, lowering peak memory on large file sets (40,000 files at one
  worker: 30.5 MiB to 25.5 MiB). ([#978](https://github.com/owenlamont/ryl/pull/978))
- Building ryl from source, as `cargo install ryl` does, needs Rust 1.100.1.
  ([#979](https://github.com/owenlamont/ryl/pull/979))

### Fixed

- `ryl format` settles in one run under `*-expand = 'auto'` when a mapping's anchor
  or tag sits on the line above it. ([#987](https://github.com/owenlamont/ryl/pull/987))
- Offline, the language server names the allowlist file to edit for an ungranted
  schema origin, and says to restart it.
  ([#976](https://github.com/owenlamont/ryl/pull/976))

## v0.30.0

### Added

- `ryl init` creates `.ryl.toml`, with ten presets available through
  `--preset`.
- TOML-only `schema` validates YAML against local JSON Schemas or HTTPS resources behind
  user origin grants, with content pins and `--offline` cache support.
- Opt-in schema headers (`# yaml-language-server: $schema=...` and `# $schema: ...`)
  select schemas per document; `none` skips validation.
- The language server offers remote-origin approval actions, watches local schema
  dependencies, and shows schema titles and descriptions on hover.
- `[format] prose` selects expression break points and protected spans when
  `prose-wrap = "always"`.
- `anchors` gains `forbid-aliases` to reject alias use.
- Notices emit GitHub annotations under GitHub Actions.

### Changed

- Formatting adds quotes required by enabled `quoted-strings` settings, except under
  `quote-style = "preserve"`.
- Formatting quotes strings that flow-context readers reject, preserving values in
  Kubernetes, Helm and Compose presets.

### Fixed

- Expression wrapping no longer panics on blank folded values after multibyte keys.
- Collection layout and scalar folding settle on the first format run, including nested
  sequences and reshaped dashes.
- The Home Assistant preset formats without a quote-style conflict warning.
- Relative root schema `$id` values resolve once, and bundled legacy metaschema
  references validate offline.
- Schema failures and CLI recovery messages explain actionable next steps.
- The TOML config schema compiles under Ajv strict mode again.

## v0.29.0

### Added

- `[format] document-start = "remove"` removes the first optional `---`, as does
  `document-start` lint fixing with `present = false`. yamlfmt and yamlfix imports
  map their marker-removal settings to the shared safe removal policy.
- Import static Prettier, yamlfmt, dprint pretty_yaml and yamlfix configs with
  `--migrate-configs`, including representable defaults. Use `--migrate-from`
  when multiple source formatters apply; the error lists accepted flag values.
  Unsupported settings produce warnings; skipped source cleanup names the reason
  and leaves the file in place to delete by hand.
  Imports apply supported YAML-only Prettier overrides, preserve supported source
  exclusions, follow local dprint inheritance, and report lint/format conflicts.
  `--migrate-stdout` exports TOML beside existing targets without overwriting them;
  skipped sources and refused writes exit `2`, as do warnings under `--strict`.
  ([#660](https://github.com/owenlamont/ryl/issues/660))
- Opt into source suppression-comment conversion with `--migrate-directives`,
  independently or alongside config import. Preview diffs before applying with
  `--migrate-write`; uncertain scopes remain unchanged with warnings.
  Runs report converted and retained comment totals plus skipped file counts.
  Official pretty_yaml `0.5.x` ignore markers are supported alongside `0.6.0`.
  Prettier config imports name the command for converting ignore comments.
  ([#660](https://github.com/owenlamont/ryl/issues/660))
- Formatter-only `# ryl format-ignore` protects the next YAML node, including
  descendants; `format-disable` / `format-enable` protect a region. Lint checks
  and lint fixes remain active.
  ([#917](https://github.com/owenlamont/ryl/issues/917))
- `[format] keep-quotes = true` retains optional scalar quotes while `quote-style`
  chooses their character. ([#916](https://github.com/owenlamont/ryl/issues/916))
- `[format] prose-wrap = "preserve" | "always" | "never"` controls prose reflow
  while preserving values and paragraph breaks. Existing `fold-long-lines`
  retains split-only behavior; configuring both settings is an error.
  ([#915](https://github.com/owenlamont/ryl/issues/915))
- Under `target-version = "1.2"`, `yaml-directive` reports a document that declares
  `%YAML 1.1` or `1.0`, and its safe fix migrates the document to 1.2 in one edit:
  `yes` becomes `true`, `0777` becomes `0o777`, `22:22` becomes `1342`, `1_000` becomes
  `1000`, and the directive becomes `%YAML 1.2`. A document holding a date, or a value
  PyYAML reads as a string and other 1.1 readers do not (`08`, `1e5`, `y`), keeps its
  report naming the first blocking value and its location, and is left as is.
  ([#365](https://github.com/owenlamont/ryl/issues/365))
- `yaml-directive` gains `present = false`, which forbids `%YAML` directives:
  its safe fix removes a `%YAML 1.2` one, and migrates a `%YAML 1.1` document before
  removing its directive. It runs beside `document-start` with `present = false`.
  ([#365](https://github.com/owenlamont/ryl/issues/365))
- Unsafe fixes, as in ruff: `--unsafe-fixes` (or `unsafe-fixes = true`) applies them
  with `check --fix` and `--diff`, and `lint.extend-safe-fixes` promotes one rule's.
  `truthy`, `octal-values` and `schema-dependent-values` gain one for a plain scalar
  YAML 1.1 and 1.2 read differently in an undeclared document: the new top-level
  `source-version` (default `"1.2"`) picks the reading kept, so `yes` becomes `"yes"`
  and `0777` becomes `777`, or under `"1.1"` `true` and `511`. `ryl check` counts the
  ones left out ("N unsafe fixes available with `--fix --unsafe-fixes`"), and
  `ryl server` offers them as quick fixes outside "Fix all".
  ([#365](https://github.com/owenlamont/ryl/issues/365))
- `[format] sequence-expand` and `mapping-expand` (`"preserve"`, `"auto"`, `"always"`,
  `"never"`, default `"preserve"`) set the line breaks inside flow collections: one line,
  or prettier's one entry per line with a trailing comma, or `"auto"` to pick one line
  where it fits `line-length`. ([#649](https://github.com/owenlamont/ryl/issues/649))
- `[format] property-order` (`"preserve"`, `"anchor-first"`, `"tag-first"`, default
  `"preserve"`) writes each node's anchor and tag in one order; `"tag-first"` matches
  prettier. ([#913](https://github.com/owenlamont/ryl/pull/913))

### Deprecated

- Legacy `yamllint` suppression comments emit one CLI deprecation notice per run,
  with a count of affected files. Aliases remain supported throughout 0.29.x;
  convert active aliases with `--migrate-directives`.
  ([#660](https://github.com/owenlamont/ryl/issues/660))

### Changed

- Lint `document-start` with `present = false` now safely strips the optional
  first `---` during `ryl check --fix`. Required document boundaries stay intact.
- **Behaviour change for `sequence-style = "flow"` / `mapping-style = "flow"`:** a flow
  collection too long for `line-length` on one line, which `ryl format` used to leave
  alone, now becomes block, and each collection nested in it stays flow only where it
  fits. Under `brace-spacing = true` the fit now counts the braces' padding.
  ([#649](https://github.com/owenlamont/ryl/issues/649))
- `indentation` expects a block body after a value's anchor and tag
  (`a: &x !!map`) `indent-width` past its key, as after a lone anchor or tag, rather
  than at the anchor's column as yamllint does; `ryl format` re-indents such bodies
  once; a parallel yamllint run will disagree on the body indentation.
  ([#913](https://github.com/owenlamont/ryl/pull/913))
- `ryl check` sorts each file's diagnostics by line, column, then rule ID, as yamllint
  and ruff do, rather than grouping them by rule. Files stay in input order.
  ([#905](https://github.com/owenlamont/ryl/issues/905))
- `ryl check --fix` parses each file once and skips fixers with nothing to fix. With
  nothing to fix it now costs about what `ryl check` does, where it took four to eight
  times as long; files that need fixes take about a third less work.

### Fixed

- Yamllint YAML configs now resolve booleans and numbers with upstream's YAML 1.1
  semantics, including `yes`/`no`, legacy octal and sexagesimal integers, during
  linting and config migration.
- Config errors name the rule, offending option and invalid value, including accepted
  values for option unions, and retain TOML line and column locations.
- Omitted mapping keys (`: value`) no longer trigger false indentation errors or
  prevent `ryl format` from formatting the surrounding document, including when
  their values have anchors or tags.
- With `fold-long-lines` and `dash-on-own-line`, `ryl format` no longer folds a scalar
  whose trailing comment keeps its mapping on the `-` line, which let a second run move
  the mapping below the `-`. ([#913](https://github.com/owenlamont/ryl/pull/913))
- With `fold-long-lines`, a `disable-line rule:line-length` comment above a flow
  collection that `sequence-style` or `mapping-style` turns into block form no longer
  stops `ryl format` folding the first entry, which a second run then folded.
  ([#906](https://github.com/owenlamont/ryl/pull/906))
- A tab after a compact mapping key's colon (`- key:\t|`) no longer stops `ryl format`
  trimming the block scalar's whitespace-only lines until a second run, nor hides them
  from `trailing-spaces`. ([#906](https://github.com/owenlamont/ryl/pull/906))
- `trailing-spaces` no longer reports a block scalar's whitespace-only content lines when
  a `:` inside an anchor or tag before it (`- &a: |+`) looked like a compact key.
  ([#906](https://github.com/owenlamont/ryl/pull/906))
- A root-anchored `exclude` pattern now skips its file when the input is an absolute
  path under a relative `-c` config, is spelled with `..` or an interior `./`, or
  sits below a `-c` config in a subdirectory; such files were linted and formatted.

## v0.28.0

### Added

- The top-level TOML setting `target-version = "1.1" | "1.2"` names the oldest YAML
  version whose readers must load `ryl format` and `--fix` output to the same values.
  The default `"1.1"` keeps today's behaviour; `"1.2"` drops the quotes only a YAML 1.1
  reader needs (`'no'`, `'1_000'`) and makes `truthy` flag only the 1.2 booleans.
  ([#576](https://github.com/owenlamont/ryl/issues/576))
- The ryl-only `yaml-directive` rule requires a `%YAML` directive on every document.
  Its safe fix stamps `%YAML 1.2` under `target-version = "1.2"`; go-yaml and
  Kubernetes reject such files, so the rule page warns against enabling it for them.
  Naming it beside `document-start` with `present = false` is a config error; when only
  `ALL` enables it, the explicit `present = false` wins, and ryl warns and skips it.
  ([#576](https://github.com/owenlamont/ryl/issues/576))
- The ryl-only `schema-dependent-values` rule flags plain scalars that YAML 1.1 and 1.2
  read differently: timestamps, sexagesimal numbers, underscored, `0b` and signed `0x`
  numbers, `08`-style leading zeros, and `y`/`n`. It reports only in documents with no
  `%YAML` directive under `target-version = "1.1"`.
  ([#600](https://github.com/owenlamont/ryl/issues/600))
- The README and installation docs list Homebrew (`brew install ryl`) and the
  community-maintained Scoop bucket.
  ([#895](https://github.com/owenlamont/ryl/issues/895))

### Changed

- `octal-values` flags a signed implicit octal such as `-0777`, which YAML 1.1 reads
  as -511 and YAML 1.2 as -777; yamllint skips it.
- A document that declares `%YAML 1.2` now drops the quotes only a YAML 1.1 reader
  needs, under `quoted-strings` and `ryl format`, whatever `target-version` says.
  ([#576](https://github.com/owenlamont/ryl/issues/576))
- `ryl check` and `ryl format --check`/`--diff` write each file's results in input
  order as the run goes, so peak memory no longer grows with the file count. At
  20,000 files, `check --enable ALL` peaks at 44 MiB (was 202 MiB), GitLab output at
  42 MiB (was 966 MiB) and `format --check` at 33 MiB (was 94 MiB). JUnit output still
  holds its body until the end, now at 286 MiB (was 448 MiB). A run that aborts on an
  error now leaves the output of the files before it, and with `YAMLLINT_FILE_ENCODING`
  set, each file's warning now precedes its diagnostics.
  ([#830](https://github.com/owenlamont/ryl/issues/830))
- On Windows and macOS, ryl uses mimalloc as its allocator, making `check` and
  `format` 3-27% faster beyond a single small file, for up to twice the peak memory.
  Linux keeps the system allocator. ([#886](https://github.com/owenlamont/ryl/issues/886))
- A directory walk skips `.git`, `.hg`, `.svn` and `.jj` directories; ruff skips `.git`,
  `.hg` and `.svn`, and yamllint lints YAML inside all four. A VCS directory or file
  named as an input is still linted. Walking reads each entry's type without a `stat`,
  so `check` on a 31,000-file Kubernetes clone takes 1.10 s (was 1.30 s), or 1.17 s
  (was 1.21 s) without `.git`.
  ([#888](https://github.com/owenlamont/ryl/issues/888))
- Release binaries and wheels ship with symbols stripped, as ruff's do, cutting the
  x86_64 Linux binary from 9.9 MB to 8.7 MB.
  ([#887](https://github.com/owenlamont/ryl/issues/887))
- The result cache hashes with BLAKE3 and stores entries in a binary format, making a
  warm `check` 3-15% faster. Caches written by older versions are ignored.
  ([#889](https://github.com/owenlamont/ryl/issues/889))
- `empty-values` no longer slows quadratically on large files with many violations:
  `check --enable ALL` on a 9.4 MiB file takes 0.87 s (was 5.7 s).
  ([#890](https://github.com/owenlamont/ryl/issues/890))
- `check` no longer slows quadratically on a long line holding many flow-collection
  entries: `check --enable ALL` on a 0.5 MiB one-line flow sequence takes 0.23 s (was
  50 s). `format --markdown` no longer re-parses the whole document for every rewritten
  YAML fence: 4 MiB of fences formats in 0.74 s (was 33 s).
  ([#897](https://github.com/owenlamont/ryl/pull/897))
- `check` reads flow punctuation and indentation from the parser's tokens instead of
  rescanning the text or copying the tokens, making it 18-23% faster with 23-30% lower
  peak memory on 2-10 MiB files; `format` is 7-8% faster.
  ([#872](https://github.com/owenlamont/ryl/issues/872))
- The token tape stores 16 bytes per token instead of 36, cutting peak memory by 6-15%
  on 2-10 MiB files at the same speed.
  ([#899](https://github.com/owenlamont/ryl/pull/899))

### Fixed

- `quoted-strings` and `ryl format` keep the quotes on spellings go-yaml reads as
  floats: `'08'`, `'1e5'` and `'-.5'` under `%YAML 1.1`, and `'0_8'` and `'1_0e5'`
  under any version but 1.2.
  ([#576](https://github.com/owenlamont/ryl/issues/576))
- `braces`, `brackets` and `format` no longer read a `#` inside a verbatim tag such as
  `!<tag:foo#bar>` as a comment, so spaces before the closing `]` or `}` are now
  flagged and removed. ([#898](https://github.com/owenlamont/ryl/pull/898))

## v0.27.0

### Added

- [ryl-action](https://github.com/marketplace/actions/ryl-action) runs ryl in GitHub
  Actions, pinned per release as `owenlamont/ryl-action@v0.27.0`.

### Changed

- `ryl server` reports open files only by default, as ruff, rumdl and biome do. The new
  `diagnosticMode` setting, named after ty's, restores the workspace-wide
  `workspace/diagnostic` scan with `"workspace"`. A mistyped server setting is now
  reported through `window/showMessage` instead of silently ignored.
  ([#407](https://github.com/owenlamont/ryl/issues/407))
- `ryl format --check` reports each file that would change as one `unformatted` finding
  at its first change, with the diff under it, as ruff does, instead of one finding per
  rule and line. `--check` and `--diff` end with a summary such as
  `1 file would be reformatted`.
  ([#843](https://github.com/owenlamont/ryl/issues/843))
- `ryl format` parses each file, or each YAML block in Markdown, once, including under
  `--check` and `--diff`, unless it reports a repair or a `not fixed` notice. Debug
  builds no longer re-check formatter output.
  ([#843](https://github.com/owenlamont/ryl/issues/843))
- A file whose first line is a Salt Jinja renderer header (`#!jinja|yaml`,
  `#!yaml_jinja`) is a template that ryl neither lints nor formats: a directory scan
  skips it, and naming it or piping it to stdin exits `2`.
  ([#781](https://github.com/owenlamont/ryl/issues/781))
- Building ryl from source, as `cargo install ryl` does, needs Rust 1.99.1.
  ([#876](https://github.com/owenlamont/ryl/pull/876))

### Fixed

- A file or Markdown block opening with `# ryl disable-file` no longer prints a syntax
  or encoding skip notice under `check --fix`/`--diff` or `ryl format`.
- `ryl format` no longer panics on a document whose re-indentation is refused while a
  hyphen-spacing edit applies.
- `sequence-style = 'flow'` converts a sequence whose items end in trailing whitespace,
  where the whole file was previously left unformatted.
- Collection conversion handles sequences flush with their mapping key, so a spacing
  change no longer prevents another collection in the document from being converted.
- Flow conversion measures width at the target indentation, so changing source
  indentation no longer changes which collections fit.
- Re-indentation preserves a block scalar's value when the final line contains spaces
  without a line break.
  ([#838](https://github.com/owenlamont/ryl/issues/838))
- `ryl format` joins a one-column mapping onto its sequence dash in one run when the
  file contains a byte order mark.
- Formatting preserves a compact collection's opening gap when the collection's
  indentation cannot be changed safely.
- Restyling a collection no longer dedents a quoted scalar's final continuation
  line that starts with `#` when the file has no final line break.
- Formatting and lint fixes preserve ytt `#@` directives and their inline spacing
  instead of converting them into ordinary comments, and the `comments` rule no
  longer reports them.
  Block collection style leaves a flow collection with a trailing directive as
  written, and the `key-ordering` fix skips a mapping holding an own-line one.
  Contributed by [@samirhvbr](https://github.com/samirhvbr) in
  [#877](https://github.com/owenlamont/ryl/pull/877), fixing
  [#780](https://github.com/owenlamont/ryl/issues/780).

## v0.26.1

### Added

- ryl builds on its own YAML parser, published as the `ryl-yaml-parser` crate.
  ([#816](https://github.com/owenlamont/ryl/pull/816))

### Changed

- `ryl format` is faster than yamlfmt, dprint and Prettier at every benchmarked size
  and file count from 4 KiB, tying yamlfmt on a single 1 KiB file. ([#787](https://github.com/owenlamont/ryl/issues/787))
- `ryl check` streams its output and writes formatted files as it goes, so memory no
  longer grows with the number of files (218 MB to 22 MB at 20,000 files).
  ([#831](https://github.com/owenlamont/ryl/pull/831))
- `ryl format` parses each file once: it no longer parses its output again to compare
  values or plans it again to confirm convergence, which rule order now guarantees.
  ([#842](https://github.com/owenlamont/ryl/issues/842))

### Fixed

- `ryl format` moves a blank-only block scalar body with its collection, so its value
  no longer changes when the collection shifts, and formats such scalars with an
  explicit indentation indicator instead of leaving the file unchanged.
  ([#849](https://github.com/owenlamont/ryl/pull/849))
- The `comments-indentation` rule, and the formatter, no longer read a trailing comment
  on a multi-line scalar's last line, or an empty block scalar's header line, as other
  than content, matching yamllint; a folded scalar no longer moves the comments after it
  on a second format.
- `ryl format` settles in one run, where it took two, for `'---' : x` (now `---: x`), the
  spaces-only lines of a blank keep-chomped body under `- key:`, and a dash it moves onto
  its own line after an explicit `:` or in a file with a byte order mark.
- `ryl format` no longer aligns a comment with a `---` or `...` line, which it may add,
  so a comment after a block scalar keeps its column when `document-end = 'add'` adds a
  marker below it.
- `ryl format` re-indents a document whose only tab follows an indicator that it respaces,
  and no longer reports one it did re-indent where folding starts a line with `-` and a
  tab.
- `ryl check --fix` keeps an indentation repair when `key-ordering` also reorders the
  file, instead of leaving the file unchanged and reporting the indentation as a syntax
  error.
- `ryl format` re-indents a block sequence holding a bare `-` item, such as a sequence
  flush with its key whose first item is empty, instead of refusing the document.
  ([#836](https://github.com/owenlamont/ryl/issues/836))
- The `indentation` rule no longer reports a sequence item after a nested sequence
  ending in a bare `-` as wrongly indented, under every `indent-sequences` setting.
  ([#836](https://github.com/owenlamont/ryl/issues/836))
- `ryl format` keeps a keep-chomped block scalar's final spaces-only line when
  re-indenting empties that line, as at indent width 1, so the scalar keeps its final
  empty line.
- Root strings resembling document markers and scalars containing a BOM keep their
  quotes in formatting and lint fixes.
  ([#806](https://github.com/owenlamont/ryl/issues/806))
- Migration warnings name the required ryl version, quote config paths, and remove
  legacy project YAML configs; `--migrate-configs` also converts TOML `yaml-files` to
  `[files].yaml`. ([#789](https://github.com/owenlamont/ryl/issues/789))

## v0.26.0

### Breaking changes

- `ryl format` and editor formatting default to indent width 2; set top-level
  `indent-width` to keep another width. Lint indentation still defaults to `consistent`.
  ([#758](https://github.com/owenlamont/ryl/issues/758))
- `ryl check` and LSP diagnostics reject spec-invalid indentation; formatting and lint
  fixes can repair indentation only when strict parsing and event preservation succeed,
  with a repair notice. ([#635](https://github.com/owenlamont/ryl/issues/635))

### Added

- `--disable <RULES>` subtracts lint rules after selection, and `--exclude <GLOBS>`
  overrides file exclusions; requested by [@entorb](https://github.com/entorb) in
  [#766](https://github.com/owenlamont/ryl/issues/766).
- TOML `[lint] strict = true` enables strict lint exit codes, overridable with
  `--no-strict`; requested by [@Winipedia](https://github.com/Winipedia) in
  [#522](https://github.com/owenlamont/ryl/issues/522).
- TOML-only `anchors.forbid-anchors-and-aliases` reports every anchor and alias without
  automatic fixes; requested by [@pygarap](https://github.com/pygarap) in
  [#515](https://github.com/owenlamont/ryl/issues/515).
- Content-hash caching speeds repeated `check` and `format` runs, with CLI, environment
  and TOML controls. ([#750](https://github.com/owenlamont/ryl/issues/750))

### Changed

- Linting, formatting and safe fixes reuse parse and scalar analysis, skip unchanged
  work and process file contents in parallel while keeping writes and diffs in input
  order. ([#748](https://github.com/owenlamont/ryl/issues/748),
  [#750](https://github.com/owenlamont/ryl/issues/750),
  [#758](https://github.com/owenlamont/ryl/issues/758))
- Parsing accepts explicit `?` keys at EOF, quoted continuations one column past block
  indentation and tabs separating explicit keys, and corrects block-scalar EOF values
  and span positions.

### Fixed

- Formatter and lint fix/diff notices follow input order, including symlink skips, parse
  skips and read errors. ([#754](https://github.com/owenlamont/ryl/issues/754))
- Rule references and agent guidance now describe strict overrides, rule/file selection,
  formatting defaults, guarded repair and encoded diff exit codes accurately.

## v0.25.1 - 2026-10-16

### Changed

- The PyPI package supports Python 3.11 to 3.15: it drops end-of-life 3.10 and
  declares 3.15, and releases smoke-test 3.15 and free-threaded 3.15t wheels.
  ([#726](https://github.com/owenlamont/ryl/issues/726))
- A new pre-commit and prek docs page covers the `ryl-check` and `ryl-format` hooks
  and running a hook with `--verbose` to see config deprecation warnings.
  ([#730](https://github.com/owenlamont/ryl/issues/730),
  [#729](https://github.com/owenlamont/ryl/issues/729))
- The ryl agent skill names the `ryl-check` and `ryl-format` pre-commit hooks.
- `ryl --help` describes ryl as a YAML linter and formatter.

### Fixed

- The SchemaStore copy of the TOML config schema drops schemars' integer `format`
  values, which SchemaStore's validator rejects.
  ([#725](https://github.com/owenlamont/ryl/pull/725))
- The quick start leads with `--enable`, inline TOML via `-d` and copying a preset
  into `.ryl.toml` instead of the deprecated YAML `extends: default`, and marks YAML
  config deprecated where it remains.
  ([#731](https://github.com/owenlamont/ryl/issues/731))
- Config deprecation warnings name a command that rewrites the file from any
  directory, `ryl --migrate-configs --migrate-write --migrate-root <config>`, instead
  of the preview-only command. Where migration cannot rewrite it (`pyproject.toml`,
  a symlink, inline `-d`, a custom-named file), the warning says what to do instead.
  ([#727](https://github.com/owenlamont/ryl/issues/727))
- A `--migrate-configs` or `--migrate-user-config` preview that lists configs now
  ends with a hint naming `--migrate-stdout` to see the migrated content and
  `--migrate-write` to apply it.
  ([#728](https://github.com/owenlamont/ryl/issues/728))

## v0.25.0 - 2026-10-16

### Added

- `ryl format` formats YAML in place, checks or previews changes, and formats YAML
  embedded in Markdown with `--markdown`.
  ([#519](https://github.com/owenlamont/ryl/pull/519),
  [#520](https://github.com/owenlamont/ryl/pull/520),
  [#538](https://github.com/owenlamont/ryl/pull/538),
  [#605](https://github.com/owenlamont/ryl/pull/605))
- `[format]` controls indentation, line endings, quotes, collections, comments,
  blank lines, folding and document markers. Unset indentation detects the file's
  existing width; `line-ending = "auto"` keeps its prevailing line ending.
  ([#550](https://github.com/owenlamont/ryl/pull/550),
  [#606](https://github.com/owenlamont/ryl/pull/606))
- `--output-format` selects output for `check` and `format --check`; only `check`
  also accepts `-f`/`--format`. ([#605](https://github.com/owenlamont/ryl/pull/605))
- Editor Format Document uses `ryl format`, including for embedded YAML in Markdown.
  ([#583](https://github.com/owenlamont/ryl/pull/583))
- Top-level TOML `line-length` and `indent-width` provide shared defaults for lint
  and format. ([#521](https://github.com/owenlamont/ryl/pull/521))
- `check --fix` can repair `colons` and `hyphens` spacing.
  ([#524](https://github.com/owenlamont/ryl/pull/524))
- `fold-long-lines` can wrap plain, quoted and folded block scalars.
  ([#523](https://github.com/owenlamont/ryl/pull/523),
  [#541](https://github.com/owenlamont/ryl/pull/541),
  [#536](https://github.com/owenlamont/ryl/pull/536))
- `sequence-style` and `mapping-style` can convert collections between flow and
  block forms; `indent-width` reindents block collections.
  ([#544](https://github.com/owenlamont/ryl/pull/544),
  [#551](https://github.com/owenlamont/ryl/pull/551),
  [#545](https://github.com/owenlamont/ryl/pull/545))
- Formatting can choose quotes that avoid escapes and configure brace spacing,
  comment spacing and blank-line limits.
  ([#539](https://github.com/owenlamont/ryl/pull/539),
  [#540](https://github.com/owenlamont/ryl/pull/540),
  [#546](https://github.com/owenlamont/ryl/pull/546))

### Changed

- Ambiguous block scalars leave the whole YAML file, or the Markdown region holding
  them, unchanged by formatting and safe fixes apart from key ordering; both commands
  name the file, line and reason on stderr.
- When formatting would change a Markdown region with mixed line endings, `format`
  names the refusal and `--check`/`--diff` fail; a fence-boundary refusal is also named.
  ([#713](https://github.com/owenlamont/ryl/pull/713))
- Indentation conflict warnings identify `indent-width` as a TOML key and point
  YAML-configured users to config migration.
  ([#713](https://github.com/owenlamont/ryl/pull/713))
- `format` and `check --fix` continue after a file write fails, report the file,
  and exit `2` after processing the remaining inputs.
  ([#714](https://github.com/owenlamont/ryl/pull/714))
- `check --fix` and `ryl format` finish unterminated block scalars with a newline
  and, when configured, a document end marker, following the YAML 1.2 reference parser.
  Adding a marker removes value-neutral indentation spaces on a final blank
  block-scalar line, but leaves a root explicit-indent marker unfixed when its
  final spaces carry value and no preserving marker append is available.
  ([#712](https://github.com/owenlamont/ryl/pull/712),
  [#715](https://github.com/owenlamont/ryl/pull/715))
- ryl TOML now separates `[lint]` and `[format]`. Run `ryl --migrate-configs`
  to preview existing configs, then add `--migrate-write` to update them.
  ([#508](https://github.com/owenlamont/ryl/pull/508))
- Top-level TOML `ignore` and `ignore-from-file` are deprecated. Replace them with
  `exclude` and `exclude-from-file`, or use `--migrate-configs --migrate-write`.
  ([#608](https://github.com/owenlamont/ryl/pull/608))
- yamllint YAML configuration is deprecated. Convert project configs with
  `ryl --migrate-configs --migrate-write` and user-global config with
  `ryl --migrate-user-config --migrate-write`; a later release will remove YAML
  config loading. ([#562](https://github.com/owenlamont/ryl/pull/562))
- `-d` accepts inline TOML; legacy YAML preset names still work with a warning.
  ([#562](https://github.com/owenlamont/ryl/pull/562))
- `format` preserves document-start markers by default, including files migrated
  from yamllint's `default` preset.
  ([#584](https://github.com/owenlamont/ryl/pull/584))
- Editor formatting and Fix All warn when lint settings conflict with formatting.
  ([#615](https://github.com/owenlamont/ryl/pull/615))
- `quoted-strings` and `format` keep quotes needed by YAML 1.1 readers, while a
  declared `%YAML 1.1` follows the lint policy for redundant quotes.
  ([#535](https://github.com/owenlamont/ryl/pull/535),
  [#560](https://github.com/owenlamont/ryl/pull/560),
  [#604](https://github.com/owenlamont/ryl/pull/604))
- Formatter previews reuse formatting and indentation detection, reducing work
  on repeated `--check` and `--diff` passes.
  ([#561](https://github.com/owenlamont/ryl/pull/561),
  [#616](https://github.com/owenlamont/ryl/pull/616))

### Fixed

- `comments-indentation` now reports, and `--fix` moves, a comment indented to the
  continuation of a multi-line quoted scalar, matching yamllint.
- A leading shebang or `#cloud-config` stays before an inserted document marker.
  ([#531](https://github.com/owenlamont/ryl/pull/531))
- `check --fix` and `format` add requested start and end markers to each document
  in a stream. ([#566](https://github.com/owenlamont/ryl/pull/566),
  [#587](https://github.com/owenlamont/ryl/pull/587))
- Editor diagnostics and fix actions stay positioned after a leading BOM.
  ([#588](https://github.com/owenlamont/ryl/pull/588))
- `quoted-strings --fix` keeps quotes on flow keys whose colon follows whitespace
  or a comment, preserving the key's meaning.
  ([#555](https://github.com/owenlamont/ryl/pull/555))
- Fixes preserve blank block-scalar content and scalar values when headers have
  comments; editor disable-line actions work inside blank-only scalars.
  ([#542](https://github.com/owenlamont/ryl/pull/542),
  [#543](https://github.com/owenlamont/ryl/pull/543),
  [#563](https://github.com/owenlamont/ryl/pull/563),
  [#573](https://github.com/owenlamont/ryl/pull/573))
- Formatting leaves lines after empty folded scalars intact and retains comments
  on dash lines. ([#559](https://github.com/owenlamont/ryl/pull/559),
  [#569](https://github.com/owenlamont/ryl/pull/569))
- Block-scalar diagnostics no longer misread an apostrophe in a plain key as a
  quote. ([#571](https://github.com/owenlamont/ryl/pull/571))
- Formatting aligns block-scalar bodies and detects indentation around document
  BOMs and explicit keys. ([#591](https://github.com/owenlamont/ryl/pull/591),
  [#626](https://github.com/owenlamont/ryl/pull/626),
  [#664](https://github.com/owenlamont/ryl/pull/664))
- Multiline double-quoted scalars can use single quotes when no required escapes
  prevent conversion. ([#662](https://github.com/owenlamont/ryl/pull/662))
- Formatting preserves encoded stdin and BOMs; encoded `check --diff` input counts
  pending fixes. ([#617](https://github.com/owenlamont/ryl/pull/617),
  [#620](https://github.com/owenlamont/ryl/pull/620))
- `format --check` writes empty reports when no files or changes are selected.
  ([#614](https://github.com/owenlamont/ryl/pull/614))
- Formatter previews reject conflicting output targets before reading inputs.
  ([#631](https://github.com/owenlamont/ryl/pull/631))
- Config migration leaves YAML sources shadowed by active TOML in place.
  ([#632](https://github.com/owenlamont/ryl/pull/632))
- Config migration preserves disabled formatting choices and handles custom YAML
  paths without guessing an ambiguous user-global ignore file.
  ([#556](https://github.com/owenlamont/ryl/pull/556),
  [#557](https://github.com/owenlamont/ryl/pull/557))
- Path matching respects Windows and macOS ASCII casing, and Windows diff paths apply
  with `git apply -p0`. ([#653](https://github.com/owenlamont/ryl/pull/653),
  [#655](https://github.com/owenlamont/ryl/pull/655))
- Formatting preserves Markdown fence boundaries and block scalar values while
  normalizing safe whitespace. ([#633](https://github.com/owenlamont/ryl/pull/633),
  [#654](https://github.com/owenlamont/ryl/pull/654),
  [#661](https://github.com/owenlamont/ryl/pull/661),
  [#669](https://github.com/owenlamont/ryl/pull/669))

### Migrating from yamllint

The new formatter has no yamllint counterpart. For `check`, the existing deliberate
differences are listed below so a migration can account for each one; see the
[examples and rationale](https://ryl-docs.pages.dev/getting-started/migrating-from-yamllint/#how-ryl-differs-from-yamllint).

| Difference | Migration step |
| :--- | :--- |
| No implicit default rules | Enable `--enable ALL` or a TOML preset. |
| Inline directives | Use `# ryl`; keep `# yamllint` standalone. |
| Colon in anchor names | Review `:` in names; ryl follows YAML grammar. |
| Duplicate input paths | Expect one check per file, even when inputs overlap. |
| Bare `\r` line breaks | Normalize to LF or CRLF if relying on yamllint's line count. |
| Document-prefix BOMs | Remove embedded BOMs if another parser rejects them. |
| CRLF scalar blanks | Review block-scalar indentation. |
| `%YAML` directives | Set the version or quote sensitive values. |
| Block scalar header comments | Review `comments` diagnostics. |
| `per-line-ignores` | Configure the ryl-only option in TOML, not yamllint YAML. |
| Open-block comments | Keep default or set `allow-any-open-indent` in TOML. |
| Own-line dash | Keep default or set `dash-on-own-line` in TOML. |
| Inline-comment gap | Keep default or set `max-spaces-from-content` in TOML. |
| JUnit and GitLab reports | Select ryl's output format for CI. |
| ryl-native user-global config | Run `ryl --migrate-user-config --migrate-write`. |
| `YAMLLINT_CONFIG_FILE` rejects TOML | Use YAML, or pass TOML with `-c`. |

## v0.24.0 - 2026-10-05

### Added

- `--enable ALL` enables every rule; `key-ordering` accepts custom key orders and
  sorts attached comments during `--fix`.
  ([#490](https://github.com/owenlamont/ryl/pull/490),
  [#494](https://github.com/owenlamont/ryl/pull/494),
  [#492](https://github.com/owenlamont/ryl/pull/492))
- `comments` accepts `max-spaces-from-content`; `truthy --fix` can recase boolean
  spellings. ([#489](https://github.com/owenlamont/ryl/pull/489),
  [#493](https://github.com/owenlamont/ryl/pull/493))
- `# ryl` directives work beside other inline comments.
  ([#488](https://github.com/owenlamont/ryl/pull/488))

### Fixed

- Corrected indentation diagnostics and ancestor config discovery when run from a
  subdirectory. ([#483](https://github.com/owenlamont/ryl/pull/483),
  [#473](https://github.com/owenlamont/ryl/pull/473))
- Counted `--fix` changes per rule and printed TOML parse errors on one line.
  ([#498](https://github.com/owenlamont/ryl/pull/498),
  [#497](https://github.com/owenlamont/ryl/pull/497))

## v0.23.0 - 2026-10-04

### Changed

- Bare `ryl <paths>` now warns; use `ryl check <paths>`.
  ([#461](https://github.com/owenlamont/ryl/pull/461))

### Fixed

- `--fix` repeats until stable and reports a pipeline that cannot converge.
  ([#465](https://github.com/owenlamont/ryl/pull/465),
  [#467](https://github.com/owenlamont/ryl/pull/467))
- Fixed `ignore` matching for absolute paths and `per-file-ignores` matching for
  resolved paths. ([#459](https://github.com/owenlamont/ryl/pull/459),
  [#460](https://github.com/owenlamont/ryl/pull/460))
- Rejected TOML-only keys in yamllint-compatible YAML configs.
  ([#441](https://github.com/owenlamont/ryl/pull/441))

## v0.22.0 - 2026-09-06

### Fixed

- The language server keeps idle `workspace/diagnostic` requests open for changes.
  ([#424](https://github.com/owenlamont/ryl/pull/424))

## v0.21.0 - 2026-06-22

### Added

- `ryl check` explicitly selects linting; bare `ryl <paths>` still works.
  ([#370](https://github.com/owenlamont/ryl/pull/370))

## v0.20.0 - 2026-06-21

### Added

- Rules respect a document's `%YAML` version directive.
  ([#363](https://github.com/owenlamont/ryl/pull/363))

### Fixed

- Closed a `%TAG`-split tag bypass in the `tags` rule.
  ([#356](https://github.com/owenlamont/ryl/pull/356))

## v0.19.1 - 2026-06-18

- Re-enabled winget publishing for Windows installs.
  ([#338](https://github.com/owenlamont/ryl/pull/338))

## v0.19.0 - 2026-06-16

### Added

- Discover ryl configs under a repository's `.config/` directory.
  ([#218](https://github.com/owenlamont/ryl/issues/218))

### Changed

- `YAMLLINT_CONFIG_FILE` accepts only yamllint YAML configs; use `-c` for TOML.
  ([#333](https://github.com/owenlamont/ryl/pull/333))

## v0.18.1 - 2026-06-15

### Fixed

- The language server sends one diagnostics channel per client.
  ([#323](https://github.com/owenlamont/ryl/pull/323))

## v0.18.0 - 2026-06-15

### Added

- `ryl server` provides language-server diagnostics and editor actions.
  ([#316](https://github.com/owenlamont/ryl/pull/316),
  [#318](https://github.com/owenlamont/ryl/pull/318))

## v0.17.0 - 2026-06-14

### Added

- Added shell completions via `--generate-completions`.
  ([#300](https://github.com/owenlamont/ryl/pull/300))
- Added JUnit XML and GitLab code-quality output, plus repeatable output targets.
  ([#301](https://github.com/owenlamont/ryl/pull/301),
  [#303](https://github.com/owenlamont/ryl/pull/303))
- Added ryl-native user-global config and `--migrate-user-config`.
  ([#307](https://github.com/owenlamont/ryl/pull/307))

## v0.16.0 - 2026-06-12

### Added

- Added `per-line-ignores`, `comments-indentation: allow-any-open-indent`, and
  `hyphens: dash-on-own-line`.
  ([#288](https://github.com/owenlamont/ryl/pull/288),
  [#293](https://github.com/owenlamont/ryl/pull/293))

### Fixed

- Treat a bare carriage return as a YAML 1.2 line break.
  ([#287](https://github.com/owenlamont/ryl/pull/287))

## v0.15.0 - 2026-06-09

### Added

- `--diff` previews safe fixes as a unified diff; `block-scalar-chomping` checks
  scalar endings. ([#282](https://github.com/owenlamont/ryl/pull/282),
  [#286](https://github.com/owenlamont/ryl/pull/286))

## v0.14.0 - 2026-06-08

### Added

- Added `merge-keys` and `unicode-line-breaks` rules.
  ([#276](https://github.com/owenlamont/ryl/pull/276),
  [#270](https://github.com/owenlamont/ryl/pull/270))
- `anchors` can flag ambiguous names; `key-duplicates` detects canonical keys
  and merge collisions.
  ([#275](https://github.com/owenlamont/ryl/pull/275),
  [#267](https://github.com/owenlamont/ryl/pull/267))

### Fixed

- Corrected a `colons` false positive on alias mapping keys.
  ([#273](https://github.com/owenlamont/ryl/pull/273))

## v0.13.0 - 2026-06-05

### Added

- Added the opt-in `tags` rule for unsafe and non-portable YAML tags.
  ([#262](https://github.com/owenlamont/ryl/pull/262))

## v0.12.0 - 2026-06-03

### Changed

- A config must explicitly enable at least one rule; ryl no longer applies the
  default preset automatically.
  ([#250](https://github.com/owenlamont/ryl/pull/250))

### Fixed

- Limited the effect of malicious YAML payloads.
  ([#249](https://github.com/owenlamont/ryl/pull/249))

## v0.11.0 - 2026-05-31

### Added

- Lint YAML embedded in Markdown, including stdin and `--fix` write-back; use
  `--markdown` to select Markdown input.
  ([#237](https://github.com/owenlamont/ryl/pull/237),
  [#241](https://github.com/owenlamont/ryl/pull/241))
- Inline directives can disable selected rules or files.
  ([#243](https://github.com/owenlamont/ryl/pull/243))

## v0.10.2 - 2026-05-29

### Fixed

- Corrected character-column and byte-offset handling across rules.
  ([#234](https://github.com/owenlamont/ryl/pull/234))

## v0.10.1 - 2026-05-27

No user-facing changes; the YAML parser implementation changed.

## v0.10.0 - 2026-05-24

### Added

- Read YAML from stdin with `-`.
  ([#225](https://github.com/owenlamont/ryl/pull/225))
- Added partial safe fixes for trailing spaces, document markers, and empty lines.
  ([#223](https://github.com/owenlamont/ryl/pull/223))

## v0.9.2 - 2026-05-18

### Fixed

- Restricted published package contents to runtime files.
  ([#216](https://github.com/owenlamont/ryl/pull/216))

## v0.9.1 - 2026-05-04

### Fixed

- Corrected `quoted-strings` autofix edge cases.
  ([#207](https://github.com/owenlamont/ryl/pull/207))

## v0.9.0 - 2026-05-03

### Added

- `quoted-strings` supports safe `--fix` rewrites.
  ([#202](https://github.com/owenlamont/ryl/pull/202))

## v0.8.0 - 2026-04-29

### Added

- Added `per-file-ignores` configuration.
  ([#200](https://github.com/owenlamont/ryl/pull/200))

### Fixed

- `quoted-strings` with single quotes allows double-quoted escape sequences.
  ([#201](https://github.com/owenlamont/ryl/pull/201))

## v0.7.0 - 2026-04-27

### Added

- Published a JSON Schema for `.ryl.toml` configuration and connected it to
  SchemaStore.
  ([#195](https://github.com/owenlamont/ryl/pull/195),
  [#196](https://github.com/owenlamont/ryl/pull/196))

## v0.6.0 - 2026-04-12

### Added

- Added more safe `--fix` rules and support for root sequences.
  ([#179](https://github.com/owenlamont/ryl/pull/179),
  [#175](https://github.com/owenlamont/ryl/pull/175))

## v0.5.0 - 2026-04-07

### Added

- `--fix` applies the first set of safe lint fixes.
  ([#171](https://github.com/owenlamont/ryl/pull/171))

## v0.4.4 - 2026-04-06

### Fixed

- Corrected the npm package executable bit.
  ([#169](https://github.com/owenlamont/ryl/pull/169))

## v0.4.3 - 2026-04-06

### Fixed

- Corrected the npm trusted-publishing runtime.
  ([#168](https://github.com/owenlamont/ryl/pull/168))

## v0.4.2 - 2026-04-06

### Added

- Added npm package publishing.
  ([#167](https://github.com/owenlamont/ryl/pull/167))

## v0.4.1 - 2026-03-04

### Fixed

- `indentation` detects unindented sequence entries with mapping values.
  ([v0.4.1 release](https://github.com/owenlamont/ryl/releases/tag/v0.4.1))

## v0.4.0 - 2026-03-02

### Added

- Added TOML configuration support.
  ([#148](https://github.com/owenlamont/ryl/pull/148))

### Fixed

- `ignore-from-file` re-inclusion matches yamllint.
  ([#146](https://github.com/owenlamont/ryl/pull/146))

## v0.3.6 - 2026-03-02

No user-facing changes; release automation was updated.

## v0.3.5 - 2026-03-01

### Fixed

- Corrected lint parity regressions found against yamllint.
  ([#143](https://github.com/owenlamont/ryl/pull/143))

## v0.3.4 - 2026-02-28

### Added

- Published a performance benchmark comparison with yamllint in the README.
  ([#138](https://github.com/owenlamont/ryl/pull/138))

## v0.3.3 - 2026-02-28

No user-facing changes; release publishing was repaired.

## v0.3.2 - 2026-02-28

### Fixed

- Improved yamllint parity for comments, indentation, document-end and truthy
  diagnostics. ([#87](https://github.com/owenlamont/ryl/pull/87))

## v0.3.1 - 2025-10-12

### Fixed

- Corrected a false undeclared-alias diagnostic.
  ([#83](https://github.com/owenlamont/ryl/pull/83))

## v0.3.0 - 2025-10-12

### Added

- Added configuration discovery and CLI lint commands.
  ([#17](https://github.com/owenlamont/ryl/pull/17))
- Added yamllint-compatible rules for YAML structure, spacing, comments, scalar
  values, ordering and document markers.
  ([v0.3.0 tag](https://github.com/owenlamont/ryl/releases/tag/v0.3.0))
- Added file-encoding support and the `anchors` rule.
  ([#76](https://github.com/owenlamont/ryl/pull/76),
  [#74](https://github.com/owenlamont/ryl/pull/74))

## v0.2.0 - 2025-09-10

No user-facing changes; publishing and coverage automation were updated.

## v0.1.0 - 2025-09-07

### Added

- First release: search for YAML files and parse them.
  ([#7](https://github.com/owenlamont/ryl/pull/7))
