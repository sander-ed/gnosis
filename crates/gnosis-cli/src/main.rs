use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use gnosis_core::Severity;
use gnosis_workspace::{self as workspace, Pack};
use serde_json::json;

#[derive(Parser)]
#[command(name = "gnosis", version, about)]
struct Cli {
    /// Project directory.
    #[arg(short = 'C', default_value = ".", global = true)]
    directory: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start a locally owned pack.
    Create {
        name: String,
        #[arg(long)]
        owner: String,
        #[arg(long, short, default_value = "")]
        description: String,
    },
    /// Install packs from a Git repository. Omit names for an interactive picker.
    Add {
        repository: String,
        packs: Vec<String>,
        #[arg(long)]
        branch: Option<String>,
    },
    /// List local and imported packs offline.
    List,
    /// Replace imported folders with their latest upstream contents, discarding local edits.
    Sync,
    /// Delete an imported folder and its local edits. Never removes authored packs.
    Remove { name: String },
    /// Check Markdown structure and local references. No initialization required.
    Lint {
        path: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

fn display(pack: &Pack) {
    let origin = pack
        .source
        .as_ref()
        .map(|s| format!("{} ({})", s.git, s.branch))
        .unwrap_or_else(|| "local".into());
    println!("{}  {}  {origin}", pack.name, pack.info.owner);
    if !pack.info.description.is_empty() {
        println!("    {}", pack.info.description);
    }
}

fn pick(offers: &[Pack]) -> Result<Vec<String>> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "specify one or more packs: gnosis add <repository> <pack>..."
    );
    for (i, pack) in offers.iter().enumerate() {
        print!("  {}. ", i + 1);
        display(pack);
    }
    print!("Select pack numbers separated by spaces (Enter to cancel): ");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    line.split_whitespace()
        .map(|s| {
            let n = s.parse::<usize>().context("expected a pack number")?;
            ensure!((1..=offers.len()).contains(&n), "unknown pack number {n}");
            Ok(offers[n - 1].name.clone())
        })
        .collect()
}

fn run(cli: Cli) -> Result<ExitCode> {
    let root = cli.directory.as_path();
    match cli.command {
        Command::Create {
            name,
            owner,
            description,
        } => {
            workspace::create(root, &name, &owner, &description)?;
            println!("Created gnosis/{name}/index.md");
        }
        Command::Add {
            repository,
            packs,
            branch,
        } => {
            let added = workspace::add(root, &repository, branch.as_deref(), |offers| {
                if packs.is_empty() {
                    pick(offers)
                } else {
                    Ok(packs)
                }
            })?;
            if added.is_empty() {
                println!("Cancelled. Nothing changed.");
            } else {
                println!(
                    "Added {}. Sync replaces local edits to imports.",
                    added.join(", ")
                );
            }
        }
        Command::List => {
            for pack in workspace::list(root)? {
                display(&pack);
            }
        }
        Command::Sync => {
            let changed = workspace::sync(root)?;
            if changed.is_empty() {
                println!("Up to date.");
            } else {
                println!("Updated {}", changed.join(", "));
            }
        }
        Command::Remove { name } => {
            workspace::remove(root, &name)?;
            println!("Removed {name}");
        }
        Command::Lint { path, json } => {
            let (count, diagnostics, error) = match workspace::lint(root, path) {
                Ok((count, diagnostics)) => (count, diagnostics, None),
                Err(e) => (0, vec![], Some(format!("{e:#}"))),
            };
            let (outcome, code) = if error.is_some() {
                ("incomplete", 2)
            } else if count == 0 {
                ("not_checked", 2)
            } else if diagnostics.iter().any(|d| d.severity == Severity::Error) {
                ("failed", 1)
            } else {
                ("passed", 0)
            };
            if json {
                println!(
                    "{}",
                    json!({
                        "operation": "lint", "schema_version": 1, "outcome": outcome,
                        "coverage": {"documents": count, "complete": code != 2},
                        "diagnostics": diagnostics, "error": error,
                    })
                );
            } else if let Some(error) = error {
                eprintln!("Lint incomplete: {error}");
            } else if count == 0 {
                eprintln!("No Markdown documents to check.");
            } else {
                for d in diagnostics {
                    println!(
                        "{}:{}..{} [{:?} {}] {}",
                        d.path, d.bytes.start, d.bytes.end, d.severity, d.code, d.message
                    );
                }
                println!("Checked {count} documents: {outcome}");
            }
            return Ok(ExitCode::from(code));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    run(Cli::parse()).unwrap_or_else(|error| {
        eprintln!("error: {error:#}");
        ExitCode::FAILURE
    })
}
