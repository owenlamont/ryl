---
name: release
description: >-
  Use when cutting a ryl release. Covers the lockstep version bump across the
  five version-bearing files, the lockfile refresh, the tag/push gate, and the
  post-release SchemaStore + Trusted-Publishing flow.
---

# Release Checklist

- Bump versions in lockstep, in the release feature branch (never a separate post-merge
  bump PR — a forgotten bump has forced one before):
  - Cargo: update `Cargo.toml` `version`.
  - Python: update `pyproject.toml` `[project].version`.
  - NPM: update `package.json` `version`.
  - Docs examples: move every `owenlamont/ryl-action@vX.Y.Z`, ryl-pre-commit `rev` and
    `uvx ryl@X.Y.Z` pin in the README, `docs/` and `skills/ryl/SKILL.md` to the new version;
    `tests/docs_release_pins.rs` fails on a stale pin.
  - If the release first ships a config deprecation, set its `deprecated_since` in
    `config_schema::DEPRECATED_TOML_KEYS` (and the test pinning that table) to this
    version. The repo's own `.ryl.toml` keeps the old shape until the `ryl-pre-commit`
    pin in `prek.toml` reaches that release (the pinned binary rejects the new keys);
    move it in the PR that bumps the pin.
- `crates/ryl-yaml-parser` is versioned on its own API, not in lockstep. Bump its
  `Cargo.toml` `version` (and ryl's dependency on it) whenever its source changed since
  its last publish; the publish job fails on a published version whose contents differ.
  Workspace dependency updates can also change the generated packaged `Cargo.lock`
  without changing parser source; the release job rejects that content drift too.
  Its first version needs one local `cargo publish -p ryl-yaml-parser` with a short-lived
  `publish-new` token (Trusted Publishing cannot create a crate); then add its Trusted
  Publishing config (`owenlamont/ryl`, `release.yml`) on crates.io and revoke the token.
- Refresh both lockfiles and validate (five version-bearing files in total):
  - Run `cargo generate-lockfile` to refresh `Cargo.lock`. This deliberately sweeps in
    semver-compatible transitive bumps — the maintainer prefers staying current, so do
    **not** revert that churn as "separate-PR noise" (a recurring past mistake). Reach
    for a frozen `cargo check` only when keeping the lockfile pinned is explicitly wanted.
    If clippy's duplicate-crate lint then fails, prefer an entry with a reason in
    `clippy.toml` over holding a crate back, since the weekly update undoes a hold. Touch
    `src/lib.rs` before rerunning clippy: a lockfile change alone can leave its cached
    result.
  - Run `uv lock` to refresh `uv.lock` (it carries the project version too).
  - Stage: `git add Cargo.toml Cargo.lock pyproject.toml package.json uv.lock`.
  - Run `prek run --all-files` (re-run if files were auto-fixed).
- Docs and notes:
  - After `cargo build --release`, refresh the `--schema-store` list with
    `uv run --script scripts/update_schema_store.py --ryl-bin target/release/ryl`, and
    review the dropped entries it prints and the addresses in the diff.

  - Draft the next entry with `uv run --script scripts/changelog.py draft vX.Y.Z`.
    It groups merged PR subjects by conventional-commit prefix; edit the draft into
    one-line user-visible changes, omitting internal refactors and CI work. Move the
    reviewed `Unreleased` items into a `## vX.Y.Z` section in `CHANGELOG.md` and
    leave an empty `## Unreleased` section above it. Verify the entry with
    `uv run --script scripts/changelog.py extract vX.Y.Z` before tagging. A missing
    or empty version section stops `release.yml` before it creates the draft release.

  - Update README/AGENTS for behavior changes.

  - **Review the dev skills** in `.agents/skills/` for any procedure that changed
    in this release (a moved command, renamed test, new wiring step), and update
    the affected `SKILL.md`. If any `.agents/skills/` file changed, refresh the
    gitignored local copies Claude Code loads (`.claude/skills/`) **from GitHub
    pinned to the release tag, after the tag is pushed** — never `--from-local`
    (that pins to unverified local state):
    Install explicit dev-skill paths so the published `skills/ryl` is excluded:

    ```sh
    for skill in .agents/skills/*/SKILL.md; do
      gh skill install owenlamont/ryl "$skill" --allow-hidden-dirs \
        --agent claude-code --scope project --pin vX.Y.Z --force
    done
    ```

    Use `gh skill update` for later refreshes.

  - Review the downstream agent skill `skills/ryl/SKILL.md` and the
    `docs/using-ryl-with-ai-agents.md` page for any behaviour, flag, format, or
    rule changes in this release. The `agent_skill_drift_guard` test catches a
    removed/renamed flag, but new flags or behaviour need a manual update. Run
    `uv run scripts/gen_llms_txt.py` after docs edits; the `gen-llms-txt` prek hook
    checks `docs/llms.txt` and `docs/llms-full.txt`.

  - Refresh `docs/parser-differences.md`: update the pins in
    `scripts/parser_differences/` (`run.py`, `Cargo.toml`, `go.mod`) to releases at
    least a week old, then run `uv run scripts/parser_differences/run.py`. It needs
    Go and Node; CI only checks the page against the committed results.

  - Summarize notable changes in the PR description; the changelog is the release
    notes source.
- Release-candidate gates, **after the version bump and before tagging**:
  - Build the release candidate with `cargo build --release`. The full corpus runs
    are not a release gate.

  - Run the scaling check (property-tests skill, *Scaling Check*); fix any flagged
    series before tagging.

  - Run the downstream report on at least two of **the maintainer's downstream repos**:

    ```sh
    uv run --script scripts/downstream_check.py --ryl-bin /absolute/path/to/target/release/ryl /path/to/downstream-a /path/to/downstream-b
    ```

    The helper installs each repo's ryl-pre-commit release pin from `prek.toml` or
    `.pre-commit-config.yaml`/`.yml`, then compares read-only whole-repo checks with the
    candidate. Frozen SHA pins select the newest upstream release tag matching the
    SHA (requiring `git` and network access); untagged commits fail rather than
    guessing a PyPI version.
    Format hooks trigger `format --check`; Markdown hooks add Markdown
    checks. Repo configuration applies, but hook file filters and hook arguments do not:
    the report intentionally checks the whole repo. Raw stdout/stderr retains every
    warning, notice and formatter filename alongside new/removed diagnostics. Exit 1
    means changes or errors need review; an exit 0 does not replace the guidance trial.

  - Read the downstream report, then upgrade at least two downstream repos using **only
    ryl's printed warnings, `--help` and published docs** as guidance. Exercise the
    upgraded hooks too, so hidden warnings or an incomplete migration appear. Record
    each repo's starting pin, warnings followed, commands, hook result and guidance
    defects in the release PR body. Any misleading or missing guidance blocks the tag:
    fix the guidance, rebuild the candidate, and repeat the affected upgrade trial.

  - Soak the property suites, the last code-quality step, so a fix for anything it
    finds lands before the timing runs below and they run once:

    ```sh
    uv run --script scripts/property_soak.py --minutes 60
    ```

    It builds the test binaries before the clock starts, then runs each `property_`
    suite round-robin with fresh seeds until the budget is spent, stopping at the first
    failure with its seed saved under `target/proptest-regressions/` (or the parser
    crate's). A failure blocks the tag: fix it with a named deterministic regression
    test (property-tests skill), then re-run the soak; re-run it only after such a fix.
    Paste the per-suite table it prints into the release PR.

  - Run the performance gate against the newest published stable `v*` release, and the
    scaling check (property-tests skill), on a GitHub runner, never locally. Push the
    branch first:

    ```sh
    gh workflow run benchmark.yml --ref <release-branch>
    gh run download <run-id> --name release-gates --dir manual_outputs/benchmarks/<run-id>
    ```

    The same dispatch runs the README benchmark in a second job. The `release-gates`
    job fails when either check fails and uploads the results anyway:
    `release-perf.md`, `release-perf.json`, `scaling.txt`, `scaling.json` and
    `lscpu.txt`. A series the scaling check flags blocks the tag until it is explained
    or fixed.

    The gate reuses the README harness's pinned real-world corpus and times 5×5 cases in
    three modes: relaxed lint, the default formatter config, and the gate's own max-work
    formatter config (`max-work/...`): the README's common-work settings, plus folding
    long lines and removing optional quotes, which the README comparison leaves out
    because not every formatter does them. Each case alternates A/B order, with 3
    warmups and 20 samples per binary; caches are disabled. The baseline is the exact
    release's PyPI wheel installed into an isolated uv tool directory, keeping
    package-launch overhead outside timing. Historical releases without a cache need no
    cache flag.
    `--previous-version vX.Y.Z` selects a published baseline explicitly;
    `--previous-bin /path/to/ryl` supports local release-binary comparisons.
    Preserve the per-case mean ± standard deviation and delta table in the release PR.
    A host-load guard applies before and throughout timing, at half the CPUs by
    default; the job passes `--max-load 100` because a runner carries no other load.
    A case blocks the tag when its mean slowdown is **strictly above 10%** and also
    larger than the two runs' combined standard deviation; a slowdown within that
    noise passes, labelled `within sample noise`. `--tolerance` changes the 10% only
    with the maintainer's agreement. Acceptance requires the maintainer
    to approve a bullet in the exact release's CHANGELOG section (dated headings are
    supported):

    ```text
    - Performance: format/100x9KiB: accepted because <reason>.
    ```

    Case names must exactly match the gate table (`lint/20x1KiB`, for example).
    Every failing case needs a separate top-level bullet with a nonempty reason;
    quoted, nested or historical markers cannot waive a regression. Re-run the gate
    after recording acceptance.

  - **Refresh the benchmark image** when the release changes timed code: any minor or
    major bump, or a patch that touches performance-relevant paths. Skip it for a
    docs/packaging/bugfix patch with no perf delta, leaving the committed
    `img/benchmark.svg` in place. Do this **in the version-bump PR, before
    squash-merge, and after the performance gate**. Bump the pins in
    `scripts/benchmark_tool_versions.toml`; the
    script installs every tool under its output directory, never globally. Push the
    branch, then use the `benchmark` job of a `benchmark.yml` run, never a local one:

    ```sh
    gh run download <run-id> --name readme-benchmark --dir manual_outputs/benchmarks/<run-id>
    cp manual_outputs/benchmarks/<run-id>/benchmark.svg img/benchmark.svg
    ```

    The run takes 1 h 15 min to 1 h 40 min and commits nothing. Take every README number
    from one run: runner hardware varies, so numbers from two runs do not compare. Name
    the runner, its processor and its core count in the README from `lscpu.txt`.
    `meta.json` records the versions, inputs, output agreement and lint diagnostics.
    Update the README tables, agreement figures and "where ryl does not win" list from
    `summary.csv` and `meta.json`, and its profile descriptions from `PROFILE_CONFIGS`.
- Tag and push (when releasing):
  - `git tag -a vX.Y.Z -m "vX.Y.Z"`
  - `git push && git push --tags`
  - `.github/workflows/release.yml` validates that the pushed tag version
    matches `Cargo.toml`, `pyproject.toml`, and `package.json` versions
    before release jobs run.
  - **Transient network/download flakes are now auto-retried in `release.yml`** (#372):
    `CARGO_NET_RETRY` retries crates.io fetches, `cross` is pre-installed (no
    `cargo install cross` crates.io hop), the QEMU manylinux/musllinux builds retry
    once, and the smoke tests loop up to three attempts. A flake that survives all
    those is rare. When one does, it is not a real failure: a failed build/upload job
    gates and *skips* the publish/finalize jobs, so nothing publishes and the tag
    stays intact. Re-run the failed jobs with `gh run rerun <run-id> --failed` (also
    re-runs the skipped downstream publish jobs); repeat if a different step flakes.
- After a successful release, run the `install.sh` and `install.ps1` commands from
  `docs/getting-started/installation.md` with `RYL_INSTALL_DIR` and `XDG_DATA_HOME`
  (`LOCALAPPDATA` on Windows) set to throwaway directories. Then run the installed
  binary's `self update` with the same variables, expecting `is up to date`. CI cannot
  check them: the URLs only resolve once the release is public.
- After a successful release, open a PR moving both `ryl==X.Y.Z` pins in
  `mega-linter-plugin-ryl/ryl.megalinter-descriptor.yml` to it. Never move them in the
  release PR: the plugin would install a version PyPI does not have yet.
  `tests/megalinter_plugin.rs` fails the next release PR if this step was missed.
- After a successful release, `.github/workflows/sync-schemastore.yml` projects
  `ryl.toml.schema.json` into SchemaStore's draft-07 format, updates the user's
  SchemaStore fork, and prints a manual upstream PR handoff for
  `owenlamont/schemastore:ryl-schema-update`.
  - Known failure: the sync branch is built directly on `upstream/master`
    (`git checkout -B … upstream/master`), so it carries upstream's `.github/workflows/`
    files; pushing them needs the App token's **workflows: write** scope. If the job
    errors with "refusing to allow an OAuth App to create or update workflow", that scope
    is missing — confirm the `actions/create-github-app-token` step requests
    `permission-workflows: write` (added in PR #265) and that the GitHub App installation
    actually grants Workflows: Read and write. The fork's `master` state is *not*
    involved (the branch never derives from it).
- After a successful release, `release.yml`'s `notify-ryl-vscode` job dispatches a
  `ryl_release` event to `owenlamont/ryl-vscode`, whose `bump-ryl` workflow opens a PR
  moving its bundled-binary pin to this release. That repo also polls weekly, so a
  failed dispatch delays the bump rather than losing it; nothing here needs re-running.
- `notify-ryl-action` likewise dispatches `ryl_release` to `owenlamont/ryl-action`,
  whose `mirror` workflow commits and tags the action pinned to this release. It reads
  published GitHub releases, so it waits on `finalize-github-release`; its 4-hourly
  schedule is the fallback.
- Publishing uses Trusted Publishing on all registries (crates.io via GitHub OIDC, PyPI
  via `pypa/gh-action-pypi-publish`, NPM via `actions/setup-node` OIDC). GitHub release
  creation is deferred until after the binaries build, kept as a draft until
  crates.io/PyPI/NPM publishing succeeds, with its body copied from that version's
  `CHANGELOG.md` section. Reruns update an existing draft's body and skip publish steps
  for a version that already exists.
- `sign-packslip` runs before the draft release, so its failure publishes nothing: re-run
  the failed jobs. After publishing, try `mise use packslip:github.com/owenlamont/ryl@X.Y.Z`;
  mise holds back an unversioned install for a day.
- The `publish-winget` job syncs the winget-pkgs fork with upstream before submitting,
  because `wingetcreate` cannot fast-forward it and `--submit` fails with "The forked
  repository could not be synced with the upstream commits" once it falls behind. If that
  error appears anyway, sync by hand
  (`gh api repos/<owner>/winget-pkgs/merge-upstream -f branch=master`) and re-run the job.
- After the release is un-drafted, the `publish-winget` job submits a winget-pkgs PR via
  `wingetcreate update owenlamont.ryl` (token: the classic `public_repo` `WINGET_PAT`
  secret in the `automation` environment). It requires the package to already exist in
  winget-pkgs from the one-time `wingetcreate new` bootstrap; `update` preserves the
  nested-portable config and `Microsoft.VCRedist.2015+` dependencies, swapping only
  version, URLs, and SHA256. Re-running a published version would attempt a duplicate
  winget PR (no existence guard, unlike the crates/PyPI/NPM steps). If that winget PR is
  blocked by a Microsoft Defender false positive (`Validation-Defender-Error` / "Installer
  failed security check"), see the `winget-defender-fp` skill.
- Social posts are optional — skip them for a routine correctness/packaging release; draft
  them only for a notable feature. When drafting, write the `.txt` files one directory up
  from the ryl clone (where drafts live) but run any post-length/status check from **inside
  the repo** (a tool run from the drafts dir fails with `not a git repo`). Respect the
  per-platform limits: BlueSky 300 chars, Mastodon 500, ASCII only. See the social-post
  drafting convention for the full per-platform link rules.
