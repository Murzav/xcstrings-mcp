mod jsonl;

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use serde_json::Value;
use xcstrings_mcp::io::fs::FsFileStore;
use xcstrings_mcp::jobs::{Action, dispatch};
use xcstrings_mcp::{FileStore, XcStringsError};

use super::common::{EXIT_VALIDATION_ISSUES, handle_error, resolve_file};

#[derive(Subcommand)]
pub enum Command {
    /// Reserve keys or resume a batch. Edit only "values" in the exported JSONL.
    Export {
        /// Comma-separated target locales, e.g. de,fr
        #[arg(long, value_delimiter = ',', required_unless_present = "batch_id")]
        locales: Vec<String>,
        /// Maximum keys to reserve (1–10000), including all dependent variations
        #[arg(long, default_value_t = 100)]
        limit: usize,
        /// Reservation duration in seconds (1–86400)
        #[arg(long, default_value_t = 1800)]
        lease_seconds: u64,
        /// Re-export an active batch without making a new reservation
        #[arg(long, conflicts_with_all = ["locales", "limit", "lease_seconds"])]
        batch_id: Option<String>,
        /// New .jsonl file (default or "-" writes JSONL to stdout)
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Path to .xcstrings file (auto-discovered if omitted)
        file: Option<PathBuf>,
    },
    /// Validate and save the complete batch as drafts
    Apply {
        /// Exported JSONL with "values" filled for every target, e.g. {"de":"Öffnen"}
        #[arg(short, long)]
        input: PathBuf,
        /// Validate without writing or completing the reservation
        #[arg(long)]
        dry_run: bool,
        /// Path to .xcstrings file (auto-discovered if omitted)
        file: Option<PathBuf>,
    },
    /// Show progress and active reservations for the requested locales
    Status {
        /// Comma-separated target locales. Omit to list all reservations without parsing.
        #[arg(long, value_delimiter = ',')]
        locales: Vec<String>,
        /// Path to .xcstrings file (auto-discovered if omitted)
        file: Option<PathBuf>,
    },
    /// Return a reserved batch to the queue without applying it
    Release {
        /// Reservation identifier from export or status
        #[arg(long)]
        batch_id: String,
        /// Path to .xcstrings file (auto-discovered if omitted)
        file: Option<PathBuf>,
    },
}

pub(super) async fn run(command: Command, pretty: bool, glossary: &Path, shared: bool) -> ExitCode {
    match execute(command, pretty, glossary, shared).await {
        Ok(code) => code,
        Err(error) => handle_error(error),
    }
}

async fn execute(
    command: Command,
    pretty: bool,
    glossary: &Path,
    shared: bool,
) -> Result<ExitCode, XcStringsError> {
    let (catalog, action) = match command {
        Command::Status { locales, file } => (resolve_file(file)?, Action::Status { locales }),
        Command::Release { batch_id, file } => (resolve_file(file)?, Action::Release { batch_id }),
        Command::Apply {
            input,
            file,
            dry_run,
        } => {
            let catalog = resolve_file(file)?;
            let batch = jsonl::parse(&FsFileStore::new().read(&input)?)?;
            let resume = Action::Resume {
                batch_id: batch.id.to_owned(),
            };
            let original = dispatch(&catalog, glossary, resume, shared).await?;
            let action = batch.into_apply(&original, dry_run)?;
            (catalog, action)
        }
        Command::Export {
            locales,
            limit,
            lease_seconds,
            batch_id,
            output,
            file,
        } => {
            let action = match batch_id {
                Some(batch_id) => Action::Resume { batch_id },
                None => Action::Claim {
                    locales,
                    limit,
                    lease_seconds,
                },
            };
            return export(
                &resolve_file(file)?,
                glossary,
                shared,
                action,
                output.as_deref(),
                pretty,
            )
            .await;
        }
    };
    let report = dispatch(&catalog, glossary, action, shared).await?;
    write_report(&report, pretty)?;
    if report["rejected"]
        .as_array()
        .is_some_and(|rows| !rows.is_empty())
    {
        Ok(ExitCode::from(EXIT_VALIDATION_ISSUES))
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

async fn export(
    catalog: &Path,
    glossary: &Path,
    shared: bool,
    action: Action,
    output: Option<&Path>,
    pretty: bool,
) -> Result<ExitCode, XcStringsError> {
    let store = FsFileStore::new();
    let output = output.filter(|path| *path != Path::new("-"));
    if let Some(path) = output {
        check_output(&store, path, glossary)?;
    }
    let fresh = matches!(action, Action::Claim { .. });
    let mut report = dispatch(catalog, glossary, action, shared).await?;
    if let Err(error) = save(&store, output, &mut report) {
        if fresh && let Some(id) = report["batch_id"].as_str() {
            let release = Action::Release {
                batch_id: id.to_owned(),
            };
            if let Err(release_error) = dispatch(catalog, glossary, release, shared).await {
                eprintln!("could not release batch {id}: {release_error}");
            }
        }
        return Err(error);
    }
    if output.is_some() {
        write_report(&report, pretty)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn check_output(store: &FsFileStore, output: &Path, glossary: &Path) -> Result<(), XcStringsError> {
    if output.extension().is_none_or(|ext| ext != "jsonl") {
        return Err(XcStringsError::InvalidPath {
            path: output.into(),
            reason: "translation output must be a new .jsonl file".into(),
        });
    }
    if store.exists(output) {
        return Err(XcStringsError::FileAlreadyExists {
            path: output.into(),
        });
    }
    let identity = store.file_identity(output)?;
    if store
        .file_identity(glossary)
        .is_ok_and(|path| path == identity)
    {
        return Err(XcStringsError::InvalidPath {
            path: output.into(),
            reason: "translation output conflicts with the glossary".into(),
        });
    }
    Ok(())
}

fn save(
    store: &FsFileStore,
    output: Option<&Path>,
    report: &mut Value,
) -> Result<(), XcStringsError> {
    let (rows, count) = jsonl::encode(report)?;
    if let Some(output) = output {
        report["output"] = serde_json::to_value(output)?;
        report["exported"] = count.into();
        store.write_if_matches(output, None, &rows)?;
    } else {
        let mut stdout = io::stdout().lock();
        stdout.write_all(rows.as_bytes())?;
        stdout.flush()?;
    }
    Ok(())
}

fn write_report(report: &Value, pretty: bool) -> Result<(), XcStringsError> {
    let mut stdout = io::stdout().lock();
    if pretty {
        serde_json::to_writer_pretty(&mut stdout, report)?;
    } else {
        serde_json::to_writer(&mut stdout, report)?;
    }
    writeln!(stdout)?;
    Ok(())
}
