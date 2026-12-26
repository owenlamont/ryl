#![forbid(unsafe_code)]
#![deny(
    clippy::all,
    clippy::pedantic,
    clippy::cargo,
    clippy::cognitive_complexity
)]

// Not Linux: there, neither mimalloc nor jemalloc beat glibc at every input size.
#[cfg(any(windows, target_os = "macos"))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod cli;

use std::process::ExitCode;

use clap::{ArgMatches, CommandFactory, FromArgMatches};
use ryl::cli_support::sanitize_control;
use ryl::config_schema::{schema_string_pretty, yaml_schema_string_pretty};

use crate::cli::args::{Cli, Commands};
use crate::cli::commands::check::run_lint;
use crate::cli::commands::format::run_format;
use crate::cli::commands::migrate::run_migration;
use crate::cli::deprecation;

fn main() -> ExitCode {
    // Keep the `ArgMatches` so `resolve_cli_targets` can recover the CLI order of the
    // repeatable `--format`/`--output-file` pairs via `indices_of`; `from_arg_matches` then
    // builds the typed `Cli` from the same matches.
    let matches = Cli::command().get_matches();
    let cli =
        Cli::from_arg_matches(&matches).expect("Cli parses from its own ArgMatches");

    let result = run_cli(&cli, &matches);
    deprecation::emit_summary();
    match result {
        Ok(code) => code,
        Err(err) => {
            // Sanitize: errors embed user-controlled paths/values that could otherwise
            // inject control sequences or a CI workflow command.
            eprintln!("{}", ryl::rules::schema::net::redact_message(&err));
            ExitCode::from(2)
        }
    }
}

fn run_cli(cli: &Cli, matches: &ArgMatches) -> Result<ExitCode, String> {
    match &cli.command {
        #[cfg(feature = "lsp")]
        Some(Commands::Server(args)) => {
            args.configure(false);
            return Ok(ryl::lsp::run());
        }
        // `ryl check`: lint via the subcommand's own args/matches (the `--format`/`--output-file`
        // indices `resolve_cli_targets` reads live in this nested `ArgMatches`, not the root's).
        Some(Commands::Check(args)) => {
            let sub = matches
                .subcommand_matches("check")
                .expect("check subcommand matches present");
            return run_lint(args, sub);
        }
        Some(Commands::Format(args)) => return run_format(args),
        #[cfg(feature = "schema-network")]
        Some(Commands::SelfCommand(crate::cli::args::SelfCommand::Update)) => {
            return run_self_update();
        }
        Some(Commands::Init { preset }) => {
            let dir = std::env::current_dir().map_err(|error| {
                format!(
                    "error: cannot resolve current directory for .ryl.toml: {error}"
                )
            })?;
            if let Some(ancestor) = ryl::config::init::write_config(&dir, *preset)? {
                eprintln!(
                    "note: .ryl.toml takes over for this subtree from {} with no inheritance",
                    sanitize_control(&ancestor.display().to_string())
                );
            }
            println!("Created .ryl.toml");
            return Ok(ExitCode::SUCCESS);
        }
        None => {}
    }

    // A meta-action that ignores every other input/flag, like the schema-print flags below.
    if let Some(shell) = cli.generate_completions {
        clap_complete::generate(
            shell,
            &mut Cli::command(),
            "ryl",
            &mut std::io::stdout(),
        );
        return Ok(ExitCode::SUCCESS);
    }

    if cli.print_toml_config_schema {
        println!("{}", schema_string_pretty());
        return Ok(ExitCode::SUCCESS);
    }

    if cli.print_yaml_config_schema {
        println!("{}", yaml_schema_string_pretty());
        return Ok(ExitCode::SUCCESS);
    }

    if cli.migrate_configs || cli.migrate_user_config || cli.migrate_directives {
        return run_migration(cli);
    }

    let args = &cli.lint_args;
    if !args.source.inputs.is_empty() && !args.lint.compatibility.no_warnings {
        eprintln!(
            "warning: bare `ryl <paths>` is deprecated; use `ryl check <paths>` instead"
        );
    }
    // Output targets are resolved inside `run_lint`/`run_stdin_lint`, where the run's config
    // (and thus a TOML `[output]` fallback) is known; `matches` carries the arg indices.
    run_lint(args, matches)
}

#[cfg(feature = "schema-network")]
fn run_self_update() -> Result<ExitCode, String> {
    let github = ryl::self_update::GitHub::new(ryl::rules::schema::net::offline(
        &ryl::config::SystemEnv,
    ));
    ryl::self_update::Install::current()
        .run(env!("CARGO_PKG_VERSION"), &github)
        .and(Ok(ExitCode::SUCCESS))
}
