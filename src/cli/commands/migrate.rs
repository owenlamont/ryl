use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ryl::cli_support::sanitize_control;
use ryl::config::{SystemEnv, user_config_migration_paths};
use ryl::migrate::{
    MigrateOptions, OutputMode as MigrateOutputMode, SourceCleanup,
    UserConfigMigration, WriteMode, migrate_configs, migrate_with_directives,
};

use crate::cli::args::Cli;

pub(crate) fn run_migration(cli: &Cli) -> Result<ExitCode, String> {
    if cli.migrate.stdout && !cli.migrate_configs && !cli.migrate_user_config {
        return Err("error: `--migrate-stdout` applies to config migration; `--migrate-directives` previews changes by default".to_string());
    }
    if !cli.lint_args.source.inputs.is_empty() {
        return Err(
            "error: migration takes no input paths; use --migrate-root <PATH> to \
             choose the migration scope"
                .to_string(),
        );
    }
    let cleanup = if let Some(suffix) = &cli.migrate.rename_old {
        SourceCleanup::RenameSuffix(suffix.clone())
    } else if cli.migrate.delete_old {
        SourceCleanup::Delete
    } else {
        SourceCleanup::Keep
    };
    let migration_root = cli
        .migrate
        .root
        .clone()
        .unwrap_or_else(|| PathBuf::from("."));
    let user_config = if cli.migrate_user_config {
        user_config_migration_paths(&SystemEnv)
            .map(|(source, target)| UserConfigMigration { source, target })
    } else {
        None
    };
    let options = MigrateOptions {
        from: cli.migrate.from,
        project_root: cli.migrate_configs.then(|| migration_root.clone()),
        user_config,
        write_mode: if cli.migrate.write {
            WriteMode::Write
        } else {
            WriteMode::Preview
        },
        output_mode: if cli.migrate.stdout {
            MigrateOutputMode::IncludeToml
        } else {
            MigrateOutputMode::SummaryOnly
        },
        cleanup,
    };
    let (result, directive_files, counts, directive_warnings) = if cli
        .migrate_directives
    {
        let migrated =
            migrate_with_directives(&options, &migration_root).map_err(|error| {
                let mut message = error.to_string();
                if let Some(source) = std::error::Error::source(&error) {
                    message.push_str(": ");
                    message.push_str(&source.to_string());
                }
                message
            })?;
        for warning in &migrated.warnings {
            eprintln!("warning: {}", sanitize_control(warning));
        }
        (
            migrated.config,
            migrated.files,
            migrated.counts,
            !migrated.warnings.is_empty(),
        )
    } else {
        (
            migrate_configs(&options)?,
            Vec::new(),
            ryl::migrate::DirectiveCounts::default(),
            false,
        )
    };
    print_config_migration(cli, &options, &result);
    if cli.migrate_directives {
        print_directive_migration(
            &migration_root,
            &directive_files,
            &counts,
            cli.migrate.write,
            cli.migrate.stdout,
        );
    }
    Ok(
        if result.skipped > 0
            || cli.lint_args.lint.compatibility.strict(false)
                && (directive_warnings || !result.warnings.is_empty())
        {
            ExitCode::from(2)
        } else {
            ExitCode::SUCCESS
        },
    )
}

fn print_config_migration(
    cli: &Cli,
    options: &MigrateOptions,
    result: &ryl::migrate::MigrateResult,
) {
    let progress = |message: String| {
        if cli.migrate.stdout {
            eprintln!("{message}");
        } else {
            println!("{message}");
        }
    };
    for warning in &result.warnings {
        eprintln!("{}", sanitize_control(warning));
    }
    for entry in &result.entries {
        progress(format!(
            "{} -> {}",
            sanitize_control(&entry.source.display().to_string()),
            sanitize_control(&entry.target.display().to_string())
        ));
    }
    let user_sources: Vec<PathBuf> =
        options.user_config.as_ref().map_or_else(Vec::new, |user| {
            let mut sources = user.ryl_config_paths();
            sources.push(user.source.clone());
            sources
        });
    if let Some(root) = &options.project_root {
        let project_migrated = result
            .entries
            .iter()
            .any(|entry| !is_user_source(&entry.source, &user_sources));
        if !project_migrated {
            progress(format!(
                "No legacy config files migrated under {}",
                sanitize_control(&root.display().to_string())
            ));
        }
    }
    if cli.migrate_user_config {
        let user_migrated = result
            .entries
            .iter()
            .any(|entry| is_user_source(&entry.source, &user_sources));
        if !user_migrated {
            progress("No user-global config migrated.".to_owned());
        }
    }
    if !cli.migrate.write && !cli.migrate.stdout && !result.entries.is_empty() {
        progress(
            "Preview only: add `--migrate-stdout` to see the migrated content, or \
             `--migrate-write` to apply it."
                .to_owned(),
        );
    }
    if options.output_mode == MigrateOutputMode::IncludeToml {
        if result.entries.len() > 1 {
            println!(
                "# Multiple targets follow; each section is a separate configuration."
            );
        }
        for entry in &result.entries {
            println!(
                "# {}",
                sanitize_control(&entry.target.display().to_string())
            );
            println!("{}", entry.toml);
        }
    }
}

fn print_directive_migration(
    root: &Path,
    files: &[ryl::migrate::DirectiveFile],
    counts: &ryl::migrate::DirectiveCounts,
    write: bool,
    toml_stdout: bool,
) {
    let progress = |message: String| {
        if toml_stdout {
            eprint!("{message}");
        } else {
            print!("{message}");
        }
    };
    if files.is_empty() && counts.retained == 0 && counts.skipped == 0 {
        progress(format!(
            "No source comments migrated under {}\n",
            sanitize_control(&root.display().to_string())
        ));
    }
    for file in files {
        if !write && let Some(diff) = &file.diff {
            progress(diff.clone());
        } else {
            progress(format!(
                "{} comments in {}\n",
                if write { "Migrated" } else { "Would migrate" },
                sanitize_control(&file.path.display().to_string())
            ));
        }
    }
    if !write && !files.is_empty() {
        progress(
            "Preview only: add `--migrate-write` to apply comment conversion.\n"
                .to_owned(),
        );
    }
    eprintln!(
        "Source comments: {} converted, {} retained, {} skipped files{}.",
        counts.converted,
        counts.retained,
        counts.skipped,
        if write { "" } else { " (preview)" }
    );
}

/// Whether a migrated `source` is a user-global config, by file identity so a relative
/// `--migrate-root` spelling still matches; a deleted source only matches literally.
fn is_user_source(source: &Path, user_sources: &[PathBuf]) -> bool {
    user_sources.iter().any(|user| {
        user == source || same_file::is_same_file(user, source).unwrap_or(false)
    })
}
