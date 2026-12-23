# /// script
# requires-python = ">=3.15"
# dependencies = ["pytest"]
# ///

from collections.abc import Iterator
from functools import partial
import hashlib
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
from threading import Thread
import time
from typing import Final
from urllib.request import urlretrieve

import pytest


SCRIPTS: Final = Path(__file__).resolve().parent.parent / "scripts"
RELEASES: Final = "https://github.com/owenlamont/ryl/releases/download"
WINDOWS: Final = sys.platform == "win32"
SCRIPT: Final = "install.ps1" if WINDOWS else "install.sh"
SHELLS: Final = [
    shell
    for shell in (("powershell", "pwsh") if WINDOWS else ("sh", "dash", "bash"))
    if shutil.which(shell)
]
OLD: Final = "v0.30.0"
NEW: Final = "v0.30.1"
TARGET: Final = {
    ("Linux", "x86_64"): "x86_64-unknown-linux-musl",
    ("Linux", "aarch64"): "aarch64-unknown-linux-musl",
    ("Darwin", "arm64"): "aarch64-apple-darwin",
    ("Windows", "AMD64"): "x86_64-pc-windows-msvc",
    ("Windows", "ARM64"): "aarch64-pc-windows-msvc",
}[platform.system(), platform.machine()]
ARCHIVE: Final = f"ryl-{TARGET}.{'zip' if WINDOWS else 'tar.gz'}"


class QuietHandler(SimpleHTTPRequestHandler):
    def log_message(self, *_args: object) -> None: ...


def _download(url: str, destination: Path, *, attempts: int = 3) -> None:
    for attempt in range(1, attempts + 1):
        try:
            urlretrieve(url, destination)
        except OSError:
            if attempt == attempts:
                raise
            time.sleep(5 * attempt)
        else:
            return


@pytest.fixture(scope="session")
def published(tmp_path_factory: pytest.TempPathFactory) -> Path:
    root = tmp_path_factory.mktemp("published")
    for tag in (OLD, NEW):
        (root / tag).mkdir()
        for name in (ARCHIVE, "SHA256SUMS"):
            _download(f"{RELEASES}/{tag}/{name}", root / tag / name)
    return root


class Sandbox:
    def __init__(self, *, root: Path, mirror: Path, url: str, shell: str) -> None:
        self.root = root
        self.mirror = mirror
        self.shell = shell
        self.bin_dir = root / "home dir" / "bin"
        self.binary = self.bin_dir / ("ryl.exe" if WINDOWS else "ryl")
        self.data = root / "data" / "ryl" / "install"
        self.env = os.environ | {
            "HOME": str(root / "home dir"),
            "USERPROFILE": str(root / "home dir"),
            "LOCALAPPDATA": str(root / "data"),
            "XDG_DATA_HOME": str(root / "data"),
            "RYL_INSTALL_DIR": str(self.bin_dir),
            "RYL_INSTALL_BASE_URL": url,
        }
        # PowerShell 7's module path hides Windows PowerShell's own modules from it.
        self.env.pop("PSMODULEPATH", None)

    def install(self, tag: str) -> subprocess.CompletedProcess[str]:
        script = self.root / SCRIPT
        source = (SCRIPTS / SCRIPT).read_text(encoding="ascii")
        script.write_text(source.replace("@RYL_TAG@", tag), encoding="ascii")
        command = (
            ["-NoProfile", "-Command", f"Get-Content -Raw '{script}' | iex"]
            if WINDOWS
            else [str(script)]
        )
        return subprocess.run(
            [self.shell, *command],
            env=self.env,
            capture_output=True,
            text=True,
            check=False,
            timeout=120,
        )

    def installed_version(self) -> str:
        return subprocess.check_output([self.binary, "--version"], text=True).strip()

    def receipt(self) -> list[str]:
        return (self.data / "receipt").read_text(encoding="utf-8").splitlines()


@pytest.fixture(params=SHELLS)
def sandbox(
    request: pytest.FixtureRequest, tmp_path: Path, published: Path
) -> Iterator[Sandbox]:
    mirror = tmp_path / "mirror"
    shutil.copytree(published, mirror)
    server = ThreadingHTTPServer(
        ("127.0.0.1", 0), partial(QuietHandler, directory=str(mirror))
    )
    Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{server.server_port}"
    yield Sandbox(root=tmp_path.resolve(), mirror=mirror, url=url, shell=request.param)
    server.shutdown()


def _digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def _output(run: subprocess.CompletedProcess[str]) -> str:
    return " ".join((run.stdout + run.stderr).split())


def test_installs_binary_receipt_and_licenses(sandbox: Sandbox) -> None:
    run = sandbox.install(NEW)
    assert run.returncode == 0, _output(run)
    assert sandbox.installed_version() == "ryl 0.30.1"
    assert sandbox.receipt() == [
        "version=1",
        f"path={sandbox.binary}",
        f"target={TARGET}",
        f"sha256={_digest(sandbox.binary)}",
    ]
    assert (sandbox.data / "licenses/ryl-yaml-parser/LICENSE").is_file()
    assert list(sandbox.bin_dir.iterdir()) == [sandbox.binary]
    assert "PATH" in run.stdout.upper()


def test_upgrade_records_both_digests_while_ryl_runs(sandbox: Sandbox) -> None:
    assert sandbox.install(OLD).returncode == 0
    old_digest = _digest(sandbox.binary)
    with subprocess.Popen([sandbox.binary, "server"], stdin=subprocess.PIPE) as server:
        run = sandbox.install(NEW)
        assert run.returncode == 0, _output(run)
        assert server.poll() is None
        server.kill()
    assert sandbox.installed_version() == "ryl 0.30.1"
    assert sandbox.receipt()[3:] == [
        f"sha256={_digest(sandbox.binary)}",
        f"sha256={old_digest}",
    ]
    assert sandbox.install(NEW).returncode == 0
    assert list(sandbox.bin_dir.iterdir()) == [sandbox.binary]


def test_foreign_binary_is_never_overwritten(sandbox: Sandbox) -> None:
    sandbox.bin_dir.mkdir(parents=True)
    sandbox.binary.write_text("someone else's")
    run = sandbox.install(NEW)
    assert run.returncode == 1
    assert "was not installed by this script" in _output(run)
    assert sandbox.binary.read_text() == "someone else's"


def test_binary_replaced_since_install_is_never_overwritten(sandbox: Sandbox) -> None:
    assert sandbox.install(OLD).returncode == 0
    sandbox.binary.write_text("someone else's")
    assert sandbox.install(NEW).returncode == 1
    assert sandbox.binary.read_text() == "someone else's"


def test_owned_binary_copied_elsewhere_is_never_overwritten(sandbox: Sandbox) -> None:
    assert sandbox.install(OLD).returncode == 0
    copy = sandbox.root / "elsewhere" / sandbox.binary.name
    copy.parent.mkdir()
    shutil.copy2(sandbox.binary, copy)
    sandbox.env["RYL_INSTALL_DIR"] = str(copy.parent)
    run = sandbox.install(NEW)
    assert run.returncode == 1
    assert "was not installed by this script" in _output(run)
    assert _digest(copy) == _digest(sandbox.binary)


@pytest.mark.skipif(WINDOWS, reason="uv tool installs symlinks only on Unix")
def test_symlink_to_an_owned_binary_is_never_replaced(sandbox: Sandbox) -> None:
    assert sandbox.install(OLD).returncode == 0
    real = sandbox.root / "elsewhere"
    sandbox.binary.rename(real)
    sandbox.binary.symlink_to(real)
    assert sandbox.install(NEW).returncode == 1
    assert sandbox.binary.is_symlink()


@pytest.mark.parametrize(
    ("sums", "message"),
    [
        pytest.param(f"{'0' * 64}  {ARCHIVE}\n", "checksum mismatch", id="mismatched"),
        pytest.param(f"{'0' * 64}  other-{ARCHIVE}\n", "does not list", id="unlisted"),
    ],
)
def test_bad_checksums_keep_the_installed_binary(
    sandbox: Sandbox, sums: str, message: str
) -> None:
    assert sandbox.install(OLD).returncode == 0
    receipt = sandbox.receipt()
    (sandbox.mirror / NEW / "SHA256SUMS").write_text(sums, newline="\n")
    run = sandbox.install(NEW)
    assert run.returncode == 1
    assert message in _output(run)
    assert sandbox.installed_version() == "ryl 0.30.0"
    assert sandbox.receipt() == receipt
    assert list(sandbox.bin_dir.iterdir()) == [sandbox.binary]


def test_missing_release_fails(sandbox: Sandbox) -> None:
    assert sandbox.install("v0.0.0").returncode == 1
    assert not sandbox.binary.exists()


def test_unreleased_script_refuses_to_run(sandbox: Sandbox) -> None:
    run = sandbox.install("@RYL_TAG@")
    assert run.returncode == 1
    assert "attached to a release" in _output(run)
    assert not sandbox.bin_dir.exists()


if __name__ == "__main__":
    raise SystemExit(pytest.main([__file__, "-q", *sys.argv[1:]]))
