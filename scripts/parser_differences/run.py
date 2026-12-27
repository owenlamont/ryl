# /// script
# requires-python = ">=3.15"
# dependencies = ["pyyaml==6.0.5", "ruamel.yaml==0.19.1"]
#
# [tool.uv]
# exclude-newer = "1 week"
# ///

"""Compare YAML parsers and write the tables in docs/parser-differences.md.

Without arguments: run every parser (needs Node, Go, Rust and the reference parser
submodule), then write the results and tables. With ``--check``: exit 1 if the tables
do not match the committed cases and results.
"""

from collections.abc import Callable, Iterator, Mapping, Sequence
from dataclasses import dataclass
import datetime
import json
import os
from pathlib import Path
import re
import subprocess  # ruff: ignore[suspicious-subprocess-import]
import sys
import tomllib
from typing import Any, Final, TypedDict

import ruamel.yaml
import yaml


HERE: Final = Path(__file__).resolve().parent
ROOT: Final = HERE.parents[1]
PAGE: Final = ROOT / "docs/parser-differences.md"
RESULTS: Final = HERE / "results.json"
REFERENCE: Final = ROOT / "tests/yaml-reference-parser"
EEMELI: Final = "yaml@2.9.1"
PIN_FILES: Final = (Path(__file__), HERE / "Cargo.lock", HERE / "go.mod")


@dataclass(frozen=True, slots=True, kw_only=True)
class Parser:
    """``pin`` captures the parser's version in ``PIN_FILES``."""

    pin: str
    judged_by: str = "1.2"
    has_values: bool = True


PARSERS: Final[Mapping[str, Parser]] = {
    "ryl": Parser(pin=r'"ryl-yaml-parser"\nversion = "(.+)"', has_values=False),
    "granit-parser": Parser(pin=r'"granit-parser"\nversion = "(.+)"', has_values=False),
    "saphyr": Parser(pin=r'"saphyr"\nversion = "(.+)"'),
    "eemeli yaml": Parser(pin=r'"yaml@(.+)"'),
    "PyYAML": Parser(pin=r'"pyyaml==(.+?)"', judged_by="1.1"),
    "ruamel.yaml": Parser(pin=r'"ruamel\.yaml==(.+?)"'),
    "go-yaml v2": Parser(pin=r"yaml/v2 v([\d.]+)", judged_by="1.1"),
    "go-yaml v3": Parser(pin=r"yaml/v3 v([\d.]+)"),
    "go-yaml v4": Parser(pin=r"yaml/v4 v([\d.]+)"),
    "reference parser": Parser(pin="", has_values=False),
}


@dataclass(frozen=True, slots=True, kw_only=True)
class Case:
    """``must`` lists the YAML versions whose spec says "must", not "should"."""

    axis: str
    yaml: str
    yaml12: str
    yaml11: str = ""
    why: str = ""
    must: Sequence[str] = ()
    documented: Sequence[str] = ()

    def expected(self, parser: str) -> str:
        """Return the result under the YAML version the parser is judged by."""
        is_1_1 = PARSERS[parser].judged_by == "1.1"
        return self.yaml11 if is_1_1 and self.yaml11 else self.yaml12

    def is_scored(self, parser: str) -> bool:
        """Return False if the parser has no value layer or its version no answer."""
        has_layer = self.axis != "values" or PARSERS[parser].has_values
        return has_layer and self.expected(parser) != "unscored"


class Results(TypedDict):
    """``outcomes`` maps each input to every parser's result."""

    date: str
    versions: dict[str, str]
    outcomes: dict[str, dict[str, str]]


def _node(event: str, events: Iterator[str], anchors: dict[str, Any]) -> Any:
    value: Any
    if event.startswith("=ALI"):
        return anchors[event.removeprefix("=ALI *")]
    if event.startswith("+MAP"):
        value = {}
        for key in iter(events.__next__, "-MAP"):
            name = _node(key, events, anchors)
            value[name] = _node(next(events), events, anchors)
    elif event.startswith("+SEQ"):
        value = [_node(item, events, anchors) for item in iter(events.__next__, "-SEQ")]
    else:
        style_and_text = re.sub(r"^=VAL (&\S+ )?(<\S+> )?", "", event)
        is_empty_plain = style_and_text == ":"
        value = None if is_empty_plain else json.loads(f'"{style_and_text[1:]}"')
    if anchor := re.match(r"\S+ (?:\{\} |\[\] )?&(\S+)", event):
        anchors[anchor[1]] = value
    return value


def _documents(events: list[str]) -> list[Any]:
    stream = iter(events)
    anchors: dict[str, Any] = {}
    return [
        _node(next(stream), stream, anchors)
        for event in stream
        if event.startswith("+DOC")
    ]


def _pyyaml(source: str) -> list[Any]:
    return list(yaml.safe_load_all(source.encode()))


def _ruamel(source: str) -> list[Any]:
    return list(ruamel.yaml.YAML(typ="safe", pure=True).load_all(source.encode()))


def _attempt(load: Callable[[Any], list[Any]], source: Any) -> list[Any] | None:
    try:
        return load(source)
    except (yaml.YAMLError, ruamel.yaml.YAMLError, AssertionError, KeyError):
        return None


def _visible(text: str) -> str:
    return "".join(c if c.isprintable() else json.dumps(c)[1:-1] for c in text)


def _show(documents: list[Any] | None) -> str:
    """Return space-separated JSON documents, with bare dates, or ``error``."""
    if documents is None:
        return "error"
    text = " ".join(
        json.dumps(doc, ensure_ascii=False, sort_keys=True, default="!date {}".format)
        for doc in documents
    )
    text = re.sub(r'"!float (.+?)"', lambda match: repr(float(match[1])), text)
    return _visible(re.sub(r'"!date (.+?)"', r"\1", text))


def _output(command: Sequence[str | Path], stdin: str = "") -> str:
    return subprocess.run(  # ruff: ignore[subprocess-without-shell-equals-true]
        command,
        input=stdin,
        stdout=subprocess.PIPE,
        encoding="utf-8",
        cwd=HERE,
        env=os.environ | {"NODE_PATH": str(ROOT / "tests/property_format/node_shims")},
        timeout=1200,
        check=True,
    ).stdout


def _run(inputs: Sequence[str]) -> Results:
    library = REFERENCE / "parser-1.2/javascript/lib"
    commands = (
        ("cargo", "run", "--quiet"),
        ("npx", "--yes", f"--package={EEMELI}", "node", "adapter.cjs", library),
        ("go", "run", "adapter.go"),
    )
    stdin = json.dumps(inputs)
    adapters = [json.loads(_output(command, stdin)) for command in commands]
    outcomes = {}
    for text, *outputs in zip(inputs, *adapters, strict=True):
        documents = {
            "PyYAML": _attempt(_pyyaml, text),
            "ruamel.yaml": _attempt(_ruamel, text),
        }
        for output in outputs:
            documents |= output
        for name in ("ryl", "granit-parser", "reference parser"):
            if events := documents[name]:
                documents[name] = _attempt(_documents, events)
        outcomes[text] = {name: _show(documents[name]) for name in PARSERS}
    pins = "".join(path.read_text(encoding="utf-8") for path in PIN_FILES)
    commit = _output(("git", "-C", REFERENCE, "rev-parse", "--short=8", "HEAD"))
    return {
        "date": datetime.datetime.now().astimezone().date().isoformat(),
        "versions": {
            name: re.findall(parser.pin, pins)[0] if parser.pin else commit.strip()
            for name, parser in PARSERS.items()
        },
        "outcomes": outcomes,
    }


def _table(header: Sequence[str], rows: Sequence[Sequence[str]]) -> str:
    lines = [header, [":---"] * len(header), *rows]
    return "\n".join(f"| {' | '.join(line)} |" for line in lines)


def _code(text: str) -> str:
    return text if text in {"error", "unscored"} else f"`{text}`"


def _misses(case: Case, results: Results) -> dict[str, str]:
    """Return the outcome of each scored parser that missed the expected result."""
    return {
        name: outcome
        for name, outcome in results["outcomes"][case.yaml].items()
        if case.is_scored(name) and outcome != case.expected(name)
    }


def _case_table(cases: Sequence[Case], results: Results) -> str:
    rows = []
    for case in cases:
        scored = {name for name in PARSERS if case.is_scored(name)}
        misses = _misses(case, results)
        groups = []
        for outcome in dict.fromkeys(misses.values()):
            names = [name for name in misses if misses[name] == outcome]
            others = scored.difference(names)
            label = f"all but {others.pop()}" if len(others) == 1 else ", ".join(names)
            groups.append(f"{label}: {_code(outcome)}")
        expected = _code(case.yaml12)
        if case.yaml11:
            expected = f"1.1: {_code(case.yaml11)}<br>1.2: {expected}"
        source = _code(_visible(case.yaml.replace("\\", r"\\")))
        rows.append([source, expected, "<br>".join(groups) or "none", case.why])
    return _table(["Input", "Expected", "Parsers that differ", "Notes"], rows)


def _score_table(cases: Sequence[Case], results: Results) -> str:
    def score(name: str, group: Sequence[Case]) -> str:
        scored = [case for case in group if case.is_scored(name)]
        passed = sum(name not in _misses(case, results) for case in scored)
        return f"{passed}/{len(scored)}" if scored else "n/a"

    rows = []
    for name, parser in PARSERS.items():
        values = [case for case in cases if case.axis == "values"]
        directives = [case for case in cases if case.axis == "directives"]
        must = [case for case in directives if parser.judged_by in case.must]
        should = [case for case in directives if parser.judged_by not in case.must]
        parse = [case for case in cases if case.axis == "parse"]
        documented = sum(
            name in case.documented and name in _misses(case, results)
            for case in values
        )
        rows.append(
            [
                name,
                results["versions"][name],
                parser.judged_by,
                score(name, values),
                str(documented or ""),
                score(name, must),
                score(name, should),
                score(name, parse),
            ]
        )
    header = "Parser,Version,Judged by,Values,Documented 1.1 exceptions"
    return _table([*header.split(","), "`%YAML` must", "`%YAML` should", "Parse"], rows)


def _render(page: str, cases: Sequence[Case], results: Results) -> str:
    def section(case: Case) -> str:
        if case.axis != "parse":
            return case.axis
        misses = _misses(case, results)
        agreeing = {name for name in PARSERS if case.is_scored(name)} - misses.keys()
        if agreeing == {"reference parser"}:
            return "outvoted"
        return next((n for n in ("ryl", "reference parser") if n in misses), "parse")

    def fill(match: re.Match[str]) -> str:
        name = match[1]
        if name == "date":
            table = f"Last verified: {results['date']}."
        elif name == "scores":
            table = _score_table(cases, results)
        else:
            table = _case_table([c for c in cases if section(c) == name], results)
        return f"<!-- table: {name} -->\n\n{table}\n\n<!-- end -->"

    return re.sub(r"<!-- table: (.+?) -->.*?<!-- end -->", fill, page, flags=re.DOTALL)


def main() -> None:
    """Refresh or check the page."""
    axes = tomllib.loads((HERE / "cases.toml").read_text(encoding="utf-8"))
    cases = [Case(axis=axis, **case) for axis in axes for case in axes[axis]]
    is_check = sys.argv[1:] == ["--check"]
    if not is_check:
        fresh = json.dumps(
            _run([case.yaml for case in cases]), indent=2, sort_keys=True
        )
        RESULTS.write_text(fresh + "\n", encoding="utf-8", newline="\n")
    results: Results = json.loads(RESULTS.read_text(encoding="utf-8"))
    for outcomes in results["outcomes"].values():
        outcomes.update({name: outcomes.pop(name) for name in PARSERS})
    page = PAGE.read_text(encoding="utf-8")
    rendered = _render(page, cases, results)
    if not is_check:
        PAGE.write_text(rendered, encoding="utf-8", newline="\n")
    elif rendered != page:
        sys.exit("Stale tables; run `uv run scripts/parser_differences/run.py`")


if __name__ == "__main__":
    main()
