# Changelog

## Unreleased

### Changed

- Relaxed parsing accepts an under-indented or tab-indented continuation line of a quoted
  scalar, as PyYAML and ruamel.yaml do; `Parser::strict_indentation_error` reports it.
  Strict parsing still rejects it.

### Fixed

- `Parser::set_anchor_offset(0)` no longer rejects valid empty anchored nodes; anchor IDs
  start at one.
- `Parser::load` and `Parser::try_load` emit nothing when called again after a scan error.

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
