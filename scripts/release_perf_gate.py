# /// script
# requires-python = ">=3.15"
# dependencies = [
#   "typer", "packaging", "py-yaml12", "pyyaml", "platformdirs", "markdown-it-py",
#   "matplotlib>=3.9,<4", "pydantic-core>=2.50,<3",
# ]
# ///

from collections.abc import Mapping, Sequence
from dataclasses import asdict, dataclass
from enum import StrEnum
import itertools
import math
import os
from pathlib import Path
from statistics import mean, stdev
import tempfile
import tomllib
from typing import Annotated, Final

from benchmark_yaml_tools import (
    corpus_files,
    first_accepted,
    load_average,
    measure,
    run_checked,
    RYL_COMMON,
    ryl_config,
    size_bounds,
    stage,
    Tool,
)
from changelog import release_notes
from downstream_check import published_binary
from markdown_it import MarkdownIt
from pydantic_core import to_json
import typer


app = typer.Typer(
    add_completion=False, context_settings={"help_option_names": ["-h", "--help"]}
)


class _Mode(StrEnum):
    LINT = "lint"
    FORMAT = "format"
    MAX_WORK = "max-work"


@dataclass(frozen=True, slots=True, kw_only=True)
class Result:
    case: str
    previous_seconds: float
    previous_sd: float
    candidate_seconds: float
    candidate_sd: float

    @property
    def delta_percent(self) -> float:
        """Positive values denote a slowdown."""
        return (self.candidate_seconds / self.previous_seconds - 1.0) * 100.0

    @property
    def within_noise(self) -> bool:
        """Whether the means differ by no more than their combined sd."""
        return abs(self.candidate_seconds - self.previous_seconds) <= math.hypot(
            self.previous_sd, self.candidate_sd
        )


_CARGO_MANIFEST: Final = Path("Cargo.toml")
_ALLOWED_EXITS: Final = {_Mode.LINT: {0, 1}, _Mode.FORMAT: {0}, _Mode.MAX_WORK: {0}}
# The README compares tools without folding; this gate compares ryl with itself, so it
# also folds long lines and removes optional quotes.
_FORMAT_CONFIGS: Final = {
    _Mode.FORMAT: ryl_config({}),
    _Mode.MAX_WORK: ryl_config(
        RYL_COMMON | {"keep-quotes": False, "fold-long-lines": True}
    ),
}


def _manifest_release() -> str:
    return f"v{tomllib.loads(_CARGO_MANIFEST.read_text())['package']['version']}"


def accepted_slowdowns(*, changelog: str, release: str) -> dict[str, str]:
    """Return `Performance: CASE: REASON` bullet acceptances from one release.

    The selected release must have a unique, nonempty section.
    """
    tokens = MarkdownIt().parse(release_notes(changelog, release))
    accepted: dict[str, str] = {}
    for index, token in enumerate(tokens):
        if (
            token.type == "inline"
            and token.level == 3
            and index > 0
            and tokens[index - 1].type == "paragraph_open"
            and index > 1
            and tokens[index - 2].type == "list_item_open"
        ):
            marker, separator, rest = token.content.partition(": ")
            case, reason_separator, reason = rest.partition(": ")
            if (
                marker == "Performance"
                and separator
                and case
                and reason_separator
                and reason.strip()
            ):
                accepted[case] = reason.strip()
    return accepted


def regressions(
    *, results: Sequence[Result], tolerance: float, accepted: Mapping[str, str]
) -> list[str]:
    """Return cases strictly beyond tolerance and sample noise, and not accepted."""
    return [
        result.case
        for result in results
        if result.candidate_seconds
        > result.previous_seconds * (1.0 + tolerance / 100.0)
        and not result.within_noise
        and result.case not in accepted
    ]


def _require_idle_host(max_load: float) -> None:
    if (load := load_average()) >= max_load:
        raise RuntimeError(
            f"host load {load:.2f} is not below {max_load:g}; timing aborted"
        )


def _tools(
    *, binary: Path, name: str, configs: Mapping[_Mode, Path]
) -> dict[_Mode, Tool]:
    help_text = run_checked([str(binary), "check", "--help"])
    cache_flags = ("--no-cache",) if "--no-cache" in help_text else ()
    argvs = {
        _Mode.LINT: ("check", *cache_flags, "-d", "extends: relaxed"),
        **{
            mode: ("format", *cache_flags, "-c", str(config))
            for mode, config in configs.items()
        },
    }
    return {
        mode: Tool(name=name, mode=mode, profile=None, argv=(str(binary), *argv))
        for mode, argv in argvs.items()
    }


def _measure(
    *,
    case: str,
    files: Sequence[Path],
    tools: Sequence[Tool],
    runs: int,
    warmup: int,
    max_load: float,
    scratch: Path,
) -> Result:
    samples: dict[str, list[float]] = {tool.name: [] for tool in tools}
    for iteration in range(warmup + runs):
        _require_idle_host(max_load)
        for tool in tools if iteration % 2 == 0 else tools[::-1]:
            work = stage(files, scratch / "work")
            sample = measure(
                tool.command(work), cwd=scratch, cache=stage([], scratch / "cache")
            )
            if sample.exit_code not in _ALLOWED_EXITS[tool.mode]:
                raise RuntimeError(f"{tool} exited {sample.exit_code} on {case}")
            if iteration >= warmup:
                samples[tool.name].append(sample.wall_seconds)
    _require_idle_host(max_load)
    previous, candidate = (samples[tool.name] for tool in tools)
    return Result(
        case=case,
        previous_seconds=mean(previous),
        previous_sd=stdev(previous),
        candidate_seconds=mean(candidate),
        candidate_sd=stdev(candidate),
    )


@app.command()
def main(
    *,
    ryl_bin: Annotated[Path, typer.Option(exists=True, dir_okay=False)],
    previous_version: Annotated[
        str | None, typer.Option(help="Default: newest published stable v* release.")
    ] = None,
    previous_bin: Annotated[
        Path | None,
        typer.Option(
            exists=True,
            dir_okay=False,
            help="Local A/B baseline instead of a published release.",
        ),
    ] = None,
    tolerance: Annotated[float, typer.Option(min=0.0)] = 10.0,
    runs: Annotated[int, typer.Option(min=15)] = 20,
    warmup: Annotated[int, typer.Option(min=1)] = 3,
    max_load: Annotated[
        float, typer.Option(help="Abort at this load; default: half the CPUs.")
    ] = (os.cpu_count() or 1) / 2,
    file_counts: str = "20,40,60,80,100",
    file_sizes_kib: str = "1,3,5,7,9",
    changelog: Path = Path("CHANGELOG.md"),
    release: Annotated[
        str | None,
        typer.Option(
            help="CHANGELOG section to read; defaults to the Cargo.toml version."
        ),
    ] = None,
    output: Path = Path("manual_outputs/benchmarks/release-perf.json"),
) -> None:
    """Gate README real-world lint, format and max-work format cases with A/B samples.

    Acquire the machine's benchmark lock before invoking; keep the JSON as evidence.

    Raises:
        typer.BadParameter: Tolerance is not finite.
        typer.Exit: Status 1 indicates an unaccepted regression.
        RuntimeError: The host is busy or the corpus lacks enough accepted files.
    """
    if not math.isfinite(tolerance):
        raise typer.BadParameter("tolerance must be finite")
    _require_idle_host(max_load)
    os.environ["RYL_NO_CACHE"] = "1"
    counts = [int(value) for value in file_counts.split(",")]
    sizes = [int(value) for value in file_sizes_kib.split(",")]
    accepted = accepted_slowdowns(
        changelog=changelog.read_text(), release=release or _manifest_release()
    )
    with tempfile.TemporaryDirectory(prefix="ryl-release-perf-") as temporary:
        root = Path(temporary)
        if previous_bin is None:
            version = (
                previous_version
                or run_checked(
                    [
                        "gh",
                        "release",
                        "list",
                        "--repo",
                        "owenlamont/ryl",
                        "--exclude-drafts",
                        "--exclude-pre-releases",
                        "--json",
                        "tagName",
                        "--jq",
                        '[.[] | select(.tagName | startswith("v"))][0].tagName',
                    ]
                ).strip()
            )
            previous_bin = published_binary(version=version, root=root)
        configs = {mode: root / f"{mode}.toml" for mode in _FORMAT_CONFIGS}
        for mode, config in configs.items():
            config.write_text(_FORMAT_CONFIGS[mode])
        binaries = {"previous": previous_bin.resolve(), "candidate": ryl_bin.resolve()}
        versions = {
            name: run_checked([str(binary), "--version"]).strip()
            for name, binary in binaries.items()
        }
        for name, binary in binaries.items():
            typer.echo(f"{name}: {versions[name]} ({binary})", err=True)
        tools = [
            _tools(binary=binary, name=name, configs=configs)
            for name, binary in binaries.items()
        ]
        typer.echo("Selecting files every binary accepts from the corpus...", err=True)
        corpus = {path: path.stat().st_size for path in corpus_files()}
        pools = {
            size: first_accepted(
                (
                    path
                    for path, size_bytes in corpus.items()
                    if size_bytes in size_bounds(size)
                ),
                max(counts),
                [tool for pair in tools for tool in pair.values()],
                root / "probe",
            )
            for size in sizes
        }
        if short := [size for size, pool in pools.items() if len(pool) < max(counts)]:
            raise RuntimeError(f"fewer than {max(counts)} files at KiB sizes {short}")
        results: list[Result] = []
        typer.echo("| Case | Previous ms ± sd | Candidate ms ± sd | Delta | Verdict |")
        typer.echo("| --- | ---: | ---: | ---: | --- |")
        for count, size, mode in itertools.product(counts, sizes, _Mode):
            result = _measure(
                case=f"{mode}/{count}x{size}KiB",
                files=pools[size][:count],
                tools=[pair[mode] for pair in tools],
                runs=runs,
                warmup=warmup,
                max_load=max_load,
                scratch=root / "time",
            )
            results.append(result)
            failing = regressions(
                results=[result], tolerance=tolerance, accepted=accepted
            )
            verdict = "FAIL" if failing else "PASS"
            if result.case in accepted:
                verdict += f"; accepted: {accepted[result.case]}"
            if result.within_noise:
                verdict += "; within sample noise"
            typer.echo(
                f"| {result.case} | {result.previous_seconds * 1000:.3f} "
                f"± {result.previous_sd * 1000:.3f} | "
                f"{result.candidate_seconds * 1000:.3f} "
                f"± {result.candidate_sd * 1000:.3f} | "
                f"{result.delta_percent:+.2f}% | {verdict} |"
            )
            output.parent.mkdir(parents=True, exist_ok=True)
            output.write_bytes(
                to_json(
                    {
                        "versions": versions,
                        "runs": runs,
                        "warmup": warmup,
                        "tolerance_percent": tolerance,
                        "release": release,
                        "accepted": accepted,
                        "inputs": {
                            f"{size}KiB": [str(path) for path in pool]
                            for size, pool in pools.items()
                        },
                        "results": [asdict(row) for row in results],
                    },
                    indent=2,
                )
                + b"\n"
            )
    failures = regressions(results=results, tolerance=tolerance, accepted=accepted)
    typer.echo(f"Gate: {'FAIL: ' + ', '.join(failures) if failures else 'PASS'}")
    raise typer.Exit(int(bool(failures)))


if __name__ == "__main__":
    app()
