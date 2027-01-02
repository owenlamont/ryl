# Changelog

## Unreleased

## 0.2.0

### Added

- `Options::accept_undeclared_aliases`, off by default, parses an alias to an undeclared
  anchor as `Event::Alias(0)`.
- `ScanError::from_kind` and `input::is_printable` are public.

### Changed

- Raised the minimum supported Rust version to 1.101.
- Common tags, block scalars and quoted scalars spanning lines allocate less.

### Fixed

- An anchor or alias name needs a space, line break or flow separator after it, so
  `&x{a: 1}` is an error.
- A block collection cannot start on the line of the `:` of an omitted key, as in
  `: - b`. `? a` followed by `: - b` stays valid.
- A `:` at the column of a `?` key that waits for its value is the value indicator with
  no space after it, so `? a` followed by `:x: 1` holds the mapping `x: 1`. It was read
  as the key `:x`. Anything but a block collection after such a `:` is the new
  `ErrorKind::MissingSpaceAfterColon`.
- Strict indentation rejects a tab that indents the line after a block scalar, as in
  `a: |\n  x\n\t\nb: 1`, unless only comments come before the document ends.
- A byte order mark in a plain scalar, block scalar or comment is an error, as in
  `a: x\u{FEFF}y`. It stays content in a quoted scalar.
- Strict indentation rejects a tab at a sequence entry's or `?` key's own column where a
  space is needed, as in `- "one\n\ttwo"`.
- Strict indentation rejects a block collection that starts after a tab, as in
  `k:\n \ta: 1` and `-\tk: v`, and a tab-indented blank line inside a plain scalar.
- A block scalar at the root of a document counts its indentation indicator from -1, so
  `|2` indents its content by one space and `|1` by none.
- A comment indented less than an indentation indicator asks ends an empty block scalar,
  as in `a: |4\n  # c`.
- A comment after a tab can follow an empty block scalar when only comments come before
  the document ends, as in `a: |\n\t# c`.

### Removed

- `Options::max_buffered_comment_events` and `ErrorKind::TooManyComments`: comment runs
  have no length limit.

## 0.1.5

### Added

- `Options::accept_misindented_quotes`, off by default, accepts a quoted scalar's
  under-indented or tab-indented continuation line;
  `Parser::strict_indentation_error` reports it.

### Changed

- Raised the default `Options::max_buffered_comment_events` from 96 to 1024.

### Fixed

- `Parser::set_anchor_offset(0)` no longer rejects valid empty anchored nodes; anchor IDs
  start at one.
- `Parser::load` and `Parser::try_load` emit nothing when called again after a scan error.
- An explicit flow-sequence entry with an empty key, such as `[? : value]`, parses as a
  single-pair mapping instead of failing.
- Root block scalar content may start with a tab, as in `|\n\ttext\n`, since YAML 1.2.2
  allows it no indentation.

## 0.1.4

### Changed

- Raised the minimum supported Rust version to 1.100.1.

## 0.1.2

### Changed

- Refreshed the packaged development-dependency lockfile.

## 0.1.1

### Changed

- Raised the minimum supported Rust version to 1.99.1.

## 0.1.0

First release as `ryl-yaml-parser`, forked from
[granit-parser](https://github.com/bourumir-wyngs/granit-parser) 2.0.0, whose changelog
records the history before the fork.

### Breaking changes

- Removed the `comments`, `error_messages`, `std` and `debug_prints` Cargo features and
  `no_std` support. Comment events, error messages and `std::io::Error` retention are
  always available; `Options::emit_comments` still turns comment emission off.
- Raised the minimum supported Rust version to 1.99.0 and moved to edition 2024.
- Removed the `dump_events`, `time_parser` and `run_parser` binaries and the examples.

### Added

- `Parser::strict_indentation_error` and `Scanner::strict_indentation_error` return the
  error strict indentation would have stopped at, so one relaxed parse also answers
  whether the input is strictly valid.

### Changed

- Relaxed parsing rejects a tab indenting a compact collection after explicit-key node
  properties, and ends a flow plain scalar before a column-0 `%`, as strict parsing,
  PyYAML and ruamel.yaml do.
