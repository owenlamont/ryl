# Installation

ryl ships as a single binary. Pick the install method that matches your
toolchain.

=== "Install script"

    Linux and Apple Silicon macOS:

    ```bash
    curl -LsSf https://github.com/owenlamont/ryl/releases/latest/download/install.sh | sh
    ```

    Windows:

    ```powershell
    powershell -ExecutionPolicy Bypass -c "irm https://github.com/owenlamont/ryl/releases/latest/download/install.ps1 | iex"
    ```

    See [Install script](#install-script) for pinned versions and paths.

=== "Cargo"

    ```bash
    cargo install ryl
    ```

=== "pip"

    ```bash
    pip install ryl
    ```

=== "npm"

    ```bash
    npm install --global @owenlamont/ryl
    ```

=== "conda"

    ```bash
    pixi global install ryl
    # or: conda install -c conda-forge ryl
    ```

=== "winget (Windows)"

    ```powershell
    winget install owenlamont.ryl
    ```

=== "Homebrew"

    ```bash
    brew install ryl
    ```

=== "Scoop (Windows)"

    ```powershell
    scoop bucket add orb https://github.com/o-l-a-v/scoop-bucket
    scoop install ryl
    ```

    The bucket is community-maintained by
    [o-l-a-v](https://github.com/o-l-a-v/scoop-bucket).

=== "mise"

    ```bash
    mise use aqua:owenlamont/ryl
    ```

    Not available for Intel Macs, which have no prebuilt binary. See [mise](#mise).

=== "Prebuilt binary"

    Download a release artifact from the
    [GitHub releases page](https://github.com/owenlamont/ryl/releases) and
    place the binary on your `PATH`.

Verify the install:

```bash
ryl --version
```

## Install script

The scripts download the release binary for your platform, check it against the
release's `SHA256SUMS`, and install it to `~/.local/bin`. Set `RYL_INSTALL_DIR` to
choose another directory. If that directory is not on your `PATH`, the script prints
what to add; it never edits your shell profile or registry.

Each release's scripts install that release. To pin a version, use its tag in the URL:

```bash
curl -LsSf https://github.com/owenlamont/ryl/releases/download/vX.Y.Z/install.sh | sh
```

To upgrade, run:

```bash
ryl self update
```

`ryl self update` and the scripts only replace a binary the scripts installed. For a
copy from pip, uv, winget or Homebrew, `ryl self update` makes no network request and
names the command to use instead. `ryl self update` does not use proxies; behind one,
run the latest script again. If an update is interrupted on Windows and `ryl` is missing,
rerun `install.ps1`.

An install receipt and the bundled licenses go in `~/.local/share/ryl/install` on Linux
and macOS (or under `$XDG_DATA_HOME`), and in `%LOCALAPPDATA%\ryl\install` on Windows.

On Windows, ryl needs the Visual C++ runtime. If the runtime is missing, the script
prints the `winget` command that installs it.

## mise

`mise use aqua:owenlamont/ryl` adds ryl to the project's `mise.toml`; add `-g` to
install it for your user. mise downloads the release binary and checks its GitHub
attestation.

From v0.32.0, each release also carries a [packslip](https://packslip.dev/), a signed
list of its binaries, shell completions and [Agent Skill](../using-ryl-with-ai-agents.md)
that mise can install from:

```bash
mise use packslip:github.com/owenlamont/ryl
```

## GitHub Actions

[ryl-action](https://github.com/marketplace/actions/ryl-action) installs the
release binary on the runner, verifies its checksum and runs `ryl check .`:

```yaml
- uses: actions/checkout@v7
- name: Check YAML lint
  uses: owenlamont/ryl-action@v0.32.0
  with:
    args: check .
- name: Check YAML formatting
  uses: owenlamont/ryl-action@v0.32.0
  with:
    args: format --check .
```

Each action tag installs the matching ryl release. ryl enables no rules without
a config, so commit a `.ryl.toml` first. The action reads the same config as local
commands. Formatter-only imports enable no lint rules: enable selected rules before
adding the lint step, or run only the formatting step. The other inputs are `version`, `config`
(passed as `-c`), `config-data` (inline config, passed whole as `-d`) and
`install-only`, which puts `ryl` on `PATH` for later steps. `args` splits on
whitespace without quote handling, so pass inline config through `config-data`.
See the [ryl-action README](https://github.com/owenlamont/ryl-action) for more
examples.

## MegaLinter

[MegaLinter](https://megalinter.io/) runs ryl through a plugin. Pin the plugin URL to a
full commit SHA, because MegaLinter runs the install command the URL serves:

```yaml
# .mega-linter.yml
PLUGINS:
  - https://raw.githubusercontent.com/owenlamont/ryl/<commit>/mega-linter-plugin-ryl/ryl.megalinter-descriptor.yml
```

The plugin adds two linters, `YAML_RYL` (`ryl check`) and `YAML_RYL_FORMAT`
(`ryl format`). `APPLY_FIXES` applies safe fixes and formatting; without it, files that
need formatting are reported as warnings. To replace yamllint and prettier with ryl, add
`YAML_YAMLLINT` and `YAML_PRETTIER` to `DISABLE_LINTERS`.

Both linters are skipped unless the repository root has a ryl TOML or yamllint config
(`ryl.toml` and `.ryl.toml` also work in `.config/`). Name a config kept anywhere else,
or in `pyproject.toml`, for each linter:

```yaml
YAML_RYL_CONFIG_FILE: pyproject.toml
YAML_RYL_FORMAT_CONFIG_FILE: pyproject.toml
```

Set both variables for a config in `.github/linters`, or a yamllint config in `.config/`.
MegaLinter runs both linters when it finds one there, but ryl does not read it unless it
is named: `ryl check` fails, and `APPLY_FIXES` reformats files with default settings.

Use MegaLinter's Docker image, because its native mode cannot run plugins yet. With
`SARIF_REPORTER: true`, MegaLinter v10.2.0 leaves `YAML_RYL_FORMAT` out of the SARIF
report and shows a false warning for it on formatted files; its beta version fixes both.

Set up tab-completion with [Shell completions](shell-completions.md), or
continue to the [Quick start](quickstart.md) to run your first lint.
