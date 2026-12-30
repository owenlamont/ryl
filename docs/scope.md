# What ryl won't do

ryl lints general YAML and can validate user-supplied JSON Schemas. Its fixes
never change what a document means, beyond the order of
[arrays you name](rules/sequence-ordering.md). Check the boundaries below before filing a request.

## Rules for one YAML flavour

ryl has no built-in rules for GitHub Actions, Kubernetes, Ansible or any other
YAML dialect. Use the dialect's own linter alongside ryl:
[actionlint](https://github.com/rhysd/actionlint),
[kube-linter](https://github.com/stackrox/kube-linter) or
[ansible-lint](https://github.com/ansible/ansible-lint).

## Rules without evidence, or for contested style

A new rule needs more than one reputable source, such as the YAML 1.2.2 spec,
yaml.org, PyYAML's documentation or the yamllint maintainers, calling it best
practice. Blog posts alone don't count. Style with no broad consensus stays out,
for example:

- `null` versus `~`
- key-naming conventions
- flow versus block sequences
- exact blank-line counts

## Rules about application content

Rules check how a document is written and what YAML itself makes of it, such as
a truthy word, an implicit octal or a merge key overriding a value. They don't
include built-in application policies. The optional [`schema`](rules/schema.md) rule
checks allowed keys and value ranges against user-supplied JSON Schemas.
Mapping key order is form,
since YAML gives it no meaning, so `key-ordering` fits. Sequence order is data, so
[`sequence-ordering`](rules/sequence-ordering.md) touches only the arrays you name as
ones whose order carries no meaning.

## Fixes that change meaning or reprint the document

`--fix` edits the document in place rather than reprinting it, and keeps its
resolved value, comments and anchors; sorting an array you name is the one exception.
That rules out:

- **Fixes that guess intent**, such as rewriting `no` to `false`: the author may
  have meant the string. One would only ever sit behind an explicit opt-in.
- **Whole-document reprinting**, the way Prettier formats YAML. Use a
  reprinting formatter if that is what you want; ryl won't become one.
  [`ryl format`](formatter.md) edits in place under the same guarantees.

## JSON Schema validation

User-supplied JSON Schemas are in scope. Remote fetching requires independent user
origin grants. In-file comment directives require explicit TOML opt-in. Lookup by file
name in a built-in list requires the user's opt-in on the command line or in the
environment. Built-in dialect policies are outside the current implementation.
