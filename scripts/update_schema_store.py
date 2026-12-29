#!/usr/bin/env -S uv run
# /// script
# requires-python = ">=3.15"
# ///
"""Regenerate the schema list behind `--schema-store` from SchemaStore's catalog.

ryl itself loads every schema, so the list holds only what ryl accepts, with every
address each schema needs.
"""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, replace
import json
import os
from pathlib import Path
import re
import subprocess  # ruff: ignore[suspicious-subprocess-import]
import tempfile
import time
from urllib.request import urlopen


CATALOG = "https://www.schemastore.org/api/json/catalog.json"
LIST = Path(__file__).resolve().parents[1] / "src/rules/schema/store.tsv"
HEADER = (
    "# Derived from the SchemaStore catalog, https://github.com/SchemaStore/schemastore,"
    " Apache-2.0 (see LICENSE-APACHE).\n"
    "# JSON Schema Store, Copyright 2015-Current Mads Kristensen and Contributors\n"
    "# Changed: only entries for YAML files that ryl can load, with the addresses each"
    " needs. Written by scripts/update_schema_store.py.\n"
    "# name\taddresses, the schema's own first\tpatterns\n"
)
UNGRANTED = re.compile(r"pass --schema-allow-origin (\S+)")
UNANSWERED = re.compile(
    r"HTTPS request failed|truncated, timed out|HTTP status (?:429|5\d\d)"
)
ATTEMPTS = 4
RETRY_SECONDS = 10
MAX_ORIGINS = 32


@dataclass(frozen=True)
class Entry:
    """One schema: its addresses, its own first, and the file patterns it covers."""

    name: str
    addresses: tuple[str, ...]
    patterns: tuple[str, ...]

    def row(self) -> str:
        """Return the entry as one line of the list."""
        return "\t".join((self.name, " ".join(self.addresses), *self.patterns))


@dataclass(frozen=True)
class Refusal:
    """Why ryl could not load a schema, and whether its host merely did not answer."""

    reason: str
    unanswered: bool


def expand(pattern: str) -> list[str]:
    """Rewrite SchemaStore's `!(name)` as a pattern and an exclusion.

    Returns:
        Patterns that need only `*`, `?` and `**`, excluding ones led by `!`.
    """
    anchored = "**/" + pattern.removeprefix("**/")
    if not (negated := re.search(r"!\(([^()|]+)\)", anchored)):
        return [anchored]
    before, after = anchored[: negated.start()], anchored[negated.end() :]
    return [f"{before}*{after}", f"!{before}{negated[1]}{after}"]


def yaml_entries(catalog: dict[str, list[dict]]) -> list[Entry]:
    """Return the catalog's entries for YAML files, one for each address."""
    entries: dict[str, Entry] = {}
    for schema in catalog["schemas"]:
        patterns = [
            part
            for pattern in schema.get("fileMatch", [])
            if pattern.endswith((".yaml", ".yml"))
            for part in expand(pattern)
        ]
        if not patterns:
            continue
        address = schema["url"].partition("#")[0]
        name = " ".join(
            "".join(c if c.isprintable() else " " for c in schema["name"]).split()
        )
        known = entries.get(address, Entry(name, (address,), ()))
        merged = tuple(dict.fromkeys((*known.patterns, *patterns)))
        entries[address] = replace(known, patterns=merged)
    return sorted(entries.values(), key=lambda entry: entry.addresses)


def run_ryl(ryl: Path, folder: Path, origins: set[str]) -> str | None:
    """Load the folder's schema with ryl.

    Returns:
        ryl's complaint, or None when the schema loaded.
    """
    grants = [f"--schema-allow-origin={origin}" for origin in sorted(origins)]
    run = subprocess.run(  # ruff: ignore[subprocess-without-shell-equals-true]
        [ryl, "check", "--no-progress", "-c", "ryl.toml", *grants, "empty.yaml"],
        cwd=folder,
        env=os.environ
        | {
            "RYL_SCHEMA_CACHE_DIR": str(folder / "cache"),
            "XDG_CONFIG_HOME": str(folder / "config"),
        },
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=False,
    )
    return run.stderr.strip() if run.returncode not in {0, 1} else None


def load(ryl: Path, entry: Entry) -> Entry | Refusal:
    """Load one schema, granting each origin it turns out to need.

    Returns:
        The entry with every address ryl fetched, or why ryl refused it.
    """
    root = entry.addresses[0]
    with tempfile.TemporaryDirectory(prefix="ryl-schema-") as name:
        folder = Path(name)
        (folder / "empty.yaml").write_text("{}\n", encoding="utf-8")
        (folder / "ryl.toml").write_text(
            f"[[lint.rules.schema.schemas]]\nurl = {json.dumps(root)}\n",
            encoding="utf-8",
        )
        origins: set[str] = set()
        attempts = 0
        while complaint := run_ryl(ryl, folder, origins):
            needed = UNGRANTED.search(complaint)
            if needed and needed[1] not in origins and len(origins) < MAX_ORIGINS:
                origins.add(needed[1])
                continue
            attempts += 1
            unanswered = UNANSWERED.search(complaint) is not None
            if not unanswered or attempts == ATTEMPTS:
                return Refusal(complaint, unanswered)
            time.sleep(RETRY_SECONDS * attempts)
        fetched = {
            json.loads(path.read_bytes().partition(b"\n")[0])["url"]
            for path in (folder / "cache").iterdir()
        }
    if root not in fetched:
        return Refusal(f"address is not in canonical form: {root}", unanswered=False)
    return replace(entry, addresses=(root, *sorted(fetched - {root})))


def previous() -> dict[str, tuple[str, ...]]:
    """Return the addresses of each schema in the current list, by its own address."""
    if not LIST.exists():
        return {}
    rows = [
        line.split("\t")[1].split(" ")
        for line in LIST.read_text(encoding="utf-8").splitlines()
        if not line.startswith("#")
    ]
    return {addresses[0]: tuple(addresses) for addresses in rows}


def main() -> None:
    """Load every listed schema with ryl and rewrite the list."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ryl-bin", type=Path, required=True)
    parser.add_argument("--catalog", default=CATALOG, help="HTTPS address or file")
    args = parser.parse_args()
    ryl = args.ryl_bin.resolve()
    if args.catalog.startswith("https://"):
        with urlopen(args.catalog, timeout=60) as response:  # ruff: ignore[suspicious-url-open-usage]
            catalog = json.load(response)
    else:
        catalog = json.loads(Path(args.catalog).read_text(encoding="utf-8"))
    entries = yaml_entries(catalog)
    known = previous()
    kept: list[Entry] = []
    with ThreadPoolExecutor(8) as pool:
        results = pool.map(lambda entry: load(ryl, entry), entries)
        for done, (entry, result) in enumerate(zip(entries, results, strict=True), 1):
            if isinstance(result, Entry):
                kept.append(result)
            elif result.unanswered and entry.addresses[0] in known:
                kept.append(replace(entry, addresses=known[entry.addresses[0]]))
                print(f"kept, no answer: {entry.name}: {result.reason}")
            else:
                verb = "WARNING, no answer" if result.unanswered else "dropped"
                print(f"{verb}: {entry.name}: {result.reason}")
            if done % 100 == 0:
                print(f"{done} of {len(entries)} loaded", flush=True)
    LIST.write_text(
        HEADER + "".join(f"{entry.row()}\n" for entry in kept),
        encoding="utf-8",
        newline="\n",
    )
    print(f"kept {len(kept)} of {len(entries)} entries")


if __name__ == "__main__":
    main()
