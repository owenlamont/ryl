# YAML parser differences

YAML parsers disagree about which files are valid and what a value means. The
tables below run ten parsers on the same small inputs and list ryl's own misses
first.

<!-- table: date -->

Last verified: 2026-12-30.

<!-- end -->

## Results

Passes out of the cases scored, on three separate axes:

- **Values**: what a plain scalar such as `0777` loads as.
- **`%YAML`**: whether a version directive is accepted or rejected. "Must" and
  "should" follow the wording of the spec.
- **Parse**: valid input read correctly and invalid input rejected.

<!-- table: scores -->

| Parser | Version | Judged by | Values | Documented 1.1 exceptions | `%YAML` must | `%YAML` should | Parse |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| ryl | 0.2.0 | 1.2 | n/a |  | 3/3 | 3/3 | 27/28 |
| granit-parser | 3.1.1 | 1.2 | n/a |  | 3/3 | 3/3 | 18/28 |
| saphyr | 0.4.1 | 1.2 | 16/17 |  | 3/3 | 2/3 | 21/28 |
| eemeli yaml | 2.9.1 | 1.2 | 17/17 |  | 2/3 | 2/3 | 21/28 |
| PyYAML | 6.0.5 | 1.1 | 12/16 |  | 1/1 | 5/5 | 13/24 |
| ruamel.yaml | 0.19.1 | 1.2 | 10/17 |  | 3/3 | 2/3 | 13/28 |
| go-yaml v2 | 2.4.5 | 1.1 | 10/16 |  | 1/1 | 2/5 | 14/24 |
| go-yaml v3 | 3.0.6 | 1.2 | 9/17 | 1 | 2/3 | 1/3 | 9/28 |
| go-yaml v4 | 4.0.0 | 1.2 | 9/17 | 2 | 2/3 | 1/3 | 17/28 |
| reference parser | d58347b9 | 1.2 | n/a |  | 3/3 | 2/3 | 23/28 |

<!-- end -->

Every case is one where at least one parser goes wrong or a reader might expect
it to, so a low score is not a conformance rate. For conformance, see the
[YAML test matrix](#conformance).

- **Judged by**: each parser is held to the YAML version it claims. Where
  YAML 1.1 gives another answer, the row shows both; `unscored` cases are not
  judged under 1.1.
- **go-yaml v3 and v4** say they support most of YAML 1.2 and keep some 1.1
  behaviour, so they are judged by 1.2. "Documented 1.1 exceptions" counts the
  misses that go-yaml's own documentation describes; the misses still count
  against the values score. go-yaml v2 claims most of both versions and
  resolves values as 1.1.
- **n/a**: ryl-yaml-parser, granit-parser and the reference parser report scalar
  text, not typed values.
- **ryl** is ryl-yaml-parser with the strict indentation that `ryl check` uses.
  **granit-parser**, the parser ryl-yaml-parser was forked from, runs with its
  default options.
- **PyYAML** runs its pure-Python `SafeLoader` and **ruamel.yaml** runs
  `YAML(typ="safe", pure=True)`. Their other loaders differ on some of these inputs:
  PyYAML's libyaml-backed `CSafeLoader` accepts `[/health?ready=true]` and rejects
  `%FOO bar` and `%YAML 1.3`, and ruamel.yaml's default round-trip loader accepts
  `a: <<`.
- **reference parser** is the JavaScript build of
  [yaml-reference-parser](https://github.com/yaml/yaml-reference-parser),
  unmodified.

In the tables below, inputs show line breaks as `\n`, tabs as `\t` and a
backslash as `\\`. Results are JSON, with dates unquoted; `error` means the
parser rejects the file.

## Where ryl is wrong

ryl accepts the lone backslash on purpose, as the
[migration guide](getting-started/migrating-from-yamllint.md#a-continuation-line-holding-only-a-backslash)
explains.

<!-- table: ryl -->

| Input | Expected | Parsers that differ | Notes |
| :--- | :--- | :--- | :--- |
| `- "a\n  \\\n  b"` | 1.1: unscored<br>1.2: error | all but reference parser: `["a b"]` | A continuation line needs a character, and a lone backslash is not one ([§7.3.1](https://yaml.org/spec/1.2.2/#731-double-quoted-style)). ryl accepts it on purpose |

<!-- end -->

## Values

<!-- table: values -->

| Input | Expected | Parsers that differ | Notes |
| :--- | :--- | :--- | :--- |
| `a: yes` | 1.1: `{"a": true}`<br>1.2: `{"a": "yes"}` | none |  |
| `a: on` | 1.1: `{"a": true}`<br>1.2: `{"a": "on"}` | none |  |
| `a: y` | 1.1: `{"a": true}`<br>1.2: `{"a": "y"}` | PyYAML: `{"a": "y"}` |  |
| `a: 0777` | 1.1: `{"a": 511}`<br>1.2: `{"a": 777}` | go-yaml v3, go-yaml v4: `{"a": 511}` |  |
| `a: 0o17` | 1.1: `{"a": "0o17"}`<br>1.2: `{"a": 15}` | go-yaml v2: `{"a": 15}` |  |
| `a: 08` | 1.1: `{"a": "08"}`<br>1.2: `{"a": 8}` | go-yaml v2, go-yaml v3, go-yaml v4: `{"a": 8.0}` |  |
| `a: 1_000` | 1.1: `{"a": 1000}`<br>1.2: `{"a": "1_000"}` | ruamel.yaml, go-yaml v3, go-yaml v4: `{"a": 1000}` |  |
| `a: 0b1010` | 1.1: `{"a": 10}`<br>1.2: `{"a": "0b1010"}` | ruamel.yaml, go-yaml v3, go-yaml v4: `{"a": 10}` |  |
| `a: -0x1F` | 1.1: `{"a": -31}`<br>1.2: `{"a": "-0x1F"}` | ruamel.yaml, go-yaml v3, go-yaml v4: `{"a": -31}` |  |
| `a: 22:22` | 1.1: `{"a": 1342}`<br>1.2: `{"a": "22:22"}` | go-yaml v2: `{"a": "22:22"}` |  |
| `a: 2026-10-10` | 1.1: `{"a": 2026-10-10}`<br>1.2: `{"a": "2026-10-10"}` | ruamel.yaml, go-yaml v3, go-yaml v4: `{"a": 2026-10-10}`<br>go-yaml v2: `{"a": "2026-10-10"}` |  |
| `a: 1e3` | 1.1: `{"a": "1e3"}`<br>1.2: `{"a": 1000.0}` | go-yaml v2: `{"a": 1000.0}` |  |
| `a: -.5` | `{"a": -0.5}` | PyYAML: `{"a": "-.5"}` |  |
| `a: ! 0777` | `{"a": "0777"}` | saphyr, ruamel.yaml: `{"a": 777}`<br>PyYAML, go-yaml v3: `{"a": 511}` |  |
| `a: {<<: {b: c}}` | 1.1: `{"a": {"b": "c"}}`<br>1.2: `{"a": {"<<": {"b": "c"}}}` | ruamel.yaml, go-yaml v3, go-yaml v4: `{"a": {"b": "c"}}` |  |
| `a: <<\nb: c` | 1.1: unscored<br>1.2: `{"a": "<<", "b": "c"}` | ruamel.yaml: error<br>go-yaml v4: `{"b": "c"}` | go-yaml v4 drops the entry ([go-yaml PR 504](https://github.com/yaml/go-yaml/pull/504), open) |
| `a: b\na: c` | error | PyYAML, go-yaml v2: `{"a": "c"}` | Keys must be unique ([§3.2.1.3](https://yaml.org/spec/1.2.2/#3213-node-comparison)) |

<!-- end -->

go-yaml v3 and v4 load `yes`, `on` and `y` as `true` into a Go `bool` field.
[YAML version compatibility](yaml-version.md#which-yaml-version-each-reader-follows)
covers more readers and how a `%YAML` directive changes each one.

## `%YAML` directives

Quotes are from YAML 1.2.2
[§6.8.1](https://yaml.org/spec/1.2.2/#681-yaml-directives).

<!-- table: directives -->

| Input | Expected | Parsers that differ | Notes |
| :--- | :--- | :--- | :--- |
| `%YAML 1.2\n---\na: b` | `{"a": "b"}` | go-yaml v2, go-yaml v3, go-yaml v4: error | A 1.2 parser "must accept" it; a 1.1 parser "should" process it |
| `%YAML 1.1\n---\na: b` | `{"a": "b"}` | none | A 1.2 parser "must also accept" it; a 1.1 parser "should" accept it |
| `%YAML 1.2\n%YAML 1.2\n---\na: b` | error | eemeli yaml: `{"a": "b"}` | A second `%YAML` directive "is an error" |
| `%YAML 1.3\n---\na: b` | `{"a": "b"}` | ruamel.yaml, go-yaml v2, go-yaml v3, go-yaml v4: error | "should be processed with an appropriate warning" |
| `%YAML 2.0\n---\na: b` | error | saphyr, eemeli yaml, reference parser: `{"a": "b"}` | "should be rejected" |
| `%FOO bar\n---\na: b` | `{"a": "b"}` | go-yaml v2, go-yaml v3, go-yaml v4: error | Unknown directives "should" be ignored with a warning ([§6.8](https://yaml.org/spec/1.2.2/#68-directives)) |

<!-- end -->

Only acceptance is scored, not whether the parser warns. go-yaml accepts
`%YAML 1.1` and nothing else;
[go-yaml issue 498](https://github.com/yaml/go-yaml/issues/498) asks for 1.2.

## Parsing

<!-- table: parse -->

| Input | Expected | Parsers that differ | Notes |
| :--- | :--- | :--- | :--- |
| `- "one\n\ttwo"` | error | granit-parser, saphyr, PyYAML, ruamel.yaml, go-yaml v2, go-yaml v3, go-yaml v4: `["one two"]` | The continuation needs a space of indentation ([§6.3](https://yaml.org/spec/1.2.2/#63-line-prefixes)) |
| `k: &x{a: 1}` | error | granit-parser: `{"k": {"a": "1"}}`<br>saphyr, ruamel.yaml: `{"k": {"a": 1}}` | An anchor name cannot hold `{`, and a space must follow it ([§6.9.2](https://yaml.org/spec/1.2.2/#692-node-anchors)) |
| `a: |\n  text\n\t\nb: 1` | error | granit-parser: `{"a": "text\n", "b": "1"}`<br>saphyr: `{"a": "text\n", "b": 1}` | A line indented by a tab is not part of the scalar, and only comments may follow it ([§8.1.1.2](https://yaml.org/spec/1.2.2/#8112-block-chomping-indicator)) |
| `: - b` | error | granit-parser, saphyr, ruamel.yaml: `{"null": ["b"]}`<br>go-yaml v4: `{"<nil>": ["b"]}` | Only the value of a `?` key may start a block collection on its line ([§8.2.2](https://yaml.org/spec/1.2.2/#822-block-mappings)) |
| `a: x\ufeffy` | error | granit-parser, eemeli yaml, PyYAML, ruamel.yaml, go-yaml v2, go-yaml v3, go-yaml v4: `{"a": "x\ufeffy"}` | A byte order mark is not content ([§5.4](https://yaml.org/spec/1.2.2/#54-line-break-characters)) |
| `|2\n  x\n` | 1.1: `"x\n"`<br>1.2: `" x\n"` | granit-parser, saphyr, eemeli yaml, ruamel.yaml, go-yaml v3, go-yaml v4: `"x\n"` | A root scalar sits at indentation -1, so its content indents by 1 ([§9.1.3](https://yaml.org/spec/1.2.2/#913-bare-documents)); 1.1 counts from 0 |
| `|1\n\ttext\n` | 1.1: error<br>1.2: `"\ttext\n"` | granit-parser, saphyr, eemeli yaml, ruamel.yaml, go-yaml v3, go-yaml v4: error | As above, so content indents by 0 |
| `[/health?ready=true]` | `["/health?ready=true"]` | PyYAML, go-yaml v2, go-yaml v3: error | A URL in a flow sequence ([§7.3.3](https://yaml.org/spec/1.2.2/#733-plain-style)) |
| `[?x]` | `["?x"]` | PyYAML, ruamel.yaml, go-yaml v2, go-yaml v3: `[{"x": null}]` | `?` starts a key only before a space ([§7.3.3](https://yaml.org/spec/1.2.2/#733-plain-style)) |
| `[:foo]` | `[":foo"]` | PyYAML, go-yaml v2, go-yaml v3: error | As above, for `:` |
| `a: &x:y b\nc: *x:y` | `{"a": "b", "c": "b"}` | PyYAML, go-yaml v2, go-yaml v3: error | An anchor name may contain `:` ([§6.9.2](https://yaml.org/spec/1.2.2/#692-node-anchors)) |
| `a: &x b\nc: {*x: d}` | 1.1: `{"a": "b", "c": {"b": "d"}}`<br>1.2: error | go-yaml v3, go-yaml v4: `{"a": "b", "c": {"b": "d"}}` | So `*x:` names an anchor that does not exist; 1.1 has no longest-match rule ([§4.1](https://yaml.org/spec/1.2.2/#41-production-syntax)) |
| `"\\/"` | 1.1: error<br>1.2: `"/"` | PyYAML: `"/"`<br>go-yaml v3: error | A JSON escape added in 1.2 ([§5.7](https://yaml.org/spec/1.2.2/#57-escaped-characters)) |
| `a: [b,\nc]` | error | granit-parser, PyYAML, ruamel.yaml, go-yaml v2, go-yaml v3, go-yaml v4: `{"a": ["b", "c"]}` | Flow content under a key must be indented ([yaml-test-suite 9C9N](https://matrix.yaml.info/details/9C9N.html)) |
| `k: 'a\nb'` | error | granit-parser, PyYAML, ruamel.yaml, go-yaml v2, go-yaml v3, go-yaml v4: `{"k": "a b"}` | As above, for a quoted scalar |
| `{a:, b: c}` | 1.1: unscored<br>1.2: `{"a": null, "b": "c"}` | ruamel.yaml, go-yaml v3: `{"a:": null, "b": "c"}` | `:` before a comma ends the key ([§7.4.2](https://yaml.org/spec/1.2.2/#742-flow-mappings)) |
| `[a,#c\nb]` | error | PyYAML, ruamel.yaml, go-yaml v2, go-yaml v3: `["a", "b"]` | A comment needs a space before it ([§6.6](https://yaml.org/spec/1.2.2/#66-comments)) |
| `-\ta` | 1.1: error<br>1.2: `["a"]` | ruamel.yaml, go-yaml v3: error | A tab as separation ([§6.2](https://yaml.org/spec/1.2.2/#62-separation-spaces)) |
| `a: b\rc: d` | `{"a": "b", "c": "d"}` | eemeli yaml: error | Carriage-return line ends ([§5.4](https://yaml.org/spec/1.2.2/#54-line-break-characters)) |
| `a: b\u0085c: d` | 1.1: `{"a": "b", "c": "d"}`<br>1.2: error | go-yaml v3, go-yaml v4: `{"a": "b", "c": "d"}` | NEL is a line break only in 1.1 ([§5.4](https://yaml.org/spec/1.2.2/#54-line-break-characters)) |
| `a: b\n...\n\ufeff---\nc: d` | `{"a": "b"} {"c": "d"}` | PyYAML, ruamel.yaml, go-yaml v2, go-yaml v3, go-yaml v4: error | A byte order mark may start any document ([§9.2](https://yaml.org/spec/1.2.2/#92-streams)) |
| `...\na: b` | 1.1: unscored<br>1.2: `{"a": "b"}` | eemeli yaml: `null {"a": "b"}`<br>ruamel.yaml, go-yaml v3: error | A leading document end marker ([§9.2](https://yaml.org/spec/1.2.2/#92-streams)) |

<!-- end -->

## Where the reference parser is wrong

The grammar decides these cases against the reference parser.

<!-- table: reference parser -->

| Input | Expected | Parsers that differ | Notes |
| :--- | :--- | :--- | :--- |
| `a: 🦀#` | `{"a": "🦀#"}` | reference parser: error | `#` after a non-space character is content ([§7.3.3](https://yaml.org/spec/1.2.2/#733-plain-style)) |
| `a:\n    - |\nb: c` | `{"a": [""], "b": "c"}` | reference parser: `{"a": ["b: c\n"]}` | The reference parser reads the sibling key as scalar content |
| `a: >\n  a\n\n\n    x\n` | `{"a": "a\n\n\n  x\n"}` | reference parser: `{"a": "a\n\n\n\n  x\n"}` | One line break per line ([§8.1.3](https://yaml.org/spec/1.2.2/#813-folded-style)) |
| `---\u00a0x` | 1.1: unscored<br>1.2: `"---\u00a0x"` | reference parser: error | A marker ends at a space, tab or line break ([§9.1.2](https://yaml.org/spec/1.2.2/#912-document-markers)) |
| `a: b\r\rc: d` | `{"a": "b", "c": "d"}` | eemeli yaml, reference parser: error | A carriage return is a line break ([§5.4](https://yaml.org/spec/1.2.2/#54-line-break-characters)) |

<!-- end -->

ryl's own tests run a copy that corrects the `🦀` and sibling-key faults and
normalises carriage returns first. The folding fault is still in that copy.

## Cases the spec leaves open

These are not scored. "Expected" is the reference parser's result.

<!-- table: silent -->

| Input | Expected | Parsers that differ | Notes |
| :--- | :--- | :--- | :--- |
| `a: |+\n  h\n ` | `{"a": "h\n\n"}` | ryl, granit-parser, saphyr, eemeli yaml, PyYAML, ruamel.yaml, go-yaml v2, go-yaml v3: `{"a": "h\n"}` | The input ends with one space, not shown here, and no line break |
| `a: |\n  b` | `{"a": "b\n"}` | PyYAML, ruamel.yaml, go-yaml v2, go-yaml v3, go-yaml v4: `{"a": "b"}` | No line break at the end of the file |
| `"\\uD83D\\uDE00"` | `"😀"` | saphyr, go-yaml v2, go-yaml v3, go-yaml v4: error<br>PyYAML, ruamel.yaml: `"\ud83d\ude00"` | A surrogate pair |

<!-- end -->

## Which tools use each parser

| Parser | Version claim | Used by |
| :--- | :--- | :--- |
| [ryl-yaml-parser](https://crates.io/crates/ryl-yaml-parser) | 1.2 | ryl |
| [granit-parser](https://github.com/bourumir-wyngs/granit-parser) | 1.2 | [prek](https://github.com/j178/prek/blob/master/Cargo.toml), [serde-saphyr](https://github.com/bourumir-wyngs/serde-saphyr/blob/master/Cargo.toml) |
| [saphyr](https://github.com/saphyr-rs/saphyr) | 1.2 | [Rolldown](https://github.com/rolldown/rolldown/blob/main/Cargo.toml) |
| [eemeli `yaml`](https://eemeli.org/yaml/) | 1.1 and 1.2, default 1.2 | [Prettier](https://github.com/prettier/prettier/blob/main/package.json), [yaml-language-server](https://github.com/redhat-developer/yaml-language-server/blob/main/package.json) |
| [PyYAML](https://github.com/yaml/pyyaml) | 1.1 | [yamllint](https://github.com/adrienverge/yamllint/blob/master/pyproject.toml), [Ansible](https://github.com/ansible/ansible/blob/devel/requirements.txt) and [pre-commit](https://github.com/pre-commit/pre-commit/blob/main/setup.cfg) (both prefer `CSafeLoader`) |
| [ruamel.yaml](https://yaml.dev/doc/ruamel.yaml/) | 1.2 | [pre-commit-hooks](https://github.com/pre-commit/pre-commit-hooks/blob/main/setup.cfg), [check-jsonschema](https://github.com/python-jsonschema/check-jsonschema/blob/main/pyproject.toml) |
| [go-yaml v2](https://pkg.go.dev/go.yaml.in/yaml/v2) | Most of 1.1 and 1.2 | [Kubernetes](https://github.com/kubernetes/kubernetes/blob/master/go.mod), [Prometheus](https://github.com/prometheus/prometheus/blob/main/go.mod) |
| [go-yaml v3](https://pkg.go.dev/go.yaml.in/yaml/v3) | Most of 1.2 | [Helm](https://github.com/helm/helm/blob/main/go.mod), [golangci-lint](https://github.com/golangci/golangci-lint/blob/main/go.mod) |
| [go-yaml v4](https://pkg.go.dev/go.yaml.in/yaml/v4) | Most of 1.2 | [Docker Compose](https://github.com/docker/compose/blob/main/go.mod), [yq](https://github.com/mikefarah/yq/blob/master/go.mod) |

Kubernetes and Helm also load files through `sigs.k8s.io/yaml`, which is built on
go-yaml v2.

## Conformance

The [YAML test matrix](https://matrix.yaml.info/) runs the full yaml-test-suite
and is the place to compare conformance. Its published data dates from January 2022
and covers no go-yaml v3 or v4, saphyr, granit-parser or ryl-yaml-parser.
ryl-yaml-parser runs the same suite in its own tests.

## Rerunning the comparison

The cases, the pinned parser versions and the raw results are in
`scripts/parser_differences` in the [ryl repository](https://github.com/owenlamont/ryl).
`uv run scripts/parser_differences/run.py` reruns every parser and rewrites the
tables. Corrections are welcome as an issue with the input and parser version.
