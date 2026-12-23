#[cfg(feature = "ingest")]
mod ingest;
mod report;
mod ui;

use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, ensure};
use clap::builder::styling::{AnsiColor, Styles};
use clap::{ColorChoice, Parser, Subcommand, ValueEnum};
use gnosis_core::Severity;
use gnosis_workspace as workspace;
use serde_json::json;

use report::{Format, ReportOptions};
use ui::{Ui, count_label};

const STYLES: Styles = Styles::styled()
    .header(AnsiColor::Cyan.on_default().bold())
    .usage(AnsiColor::Cyan.on_default().bold())
    .literal(AnsiColor::Green.on_default().bold())
    .placeholder(AnsiColor::Magenta.on_default());

#[derive(Parser)]
#[command(name = "gnosis", version, styles = STYLES,
    about = "Write, check and share context packs with Git",
    after_help = "Start here:\n  gnosis create risk --owner \"Credit Risk\"\n  gnosis new risk rules/default --body \"Default starts after 90 days.\"\n  gnosis lint\n\nRun gnosis without arguments to see this workspace.")]
struct Cli {
    /// Project directory.
    #[arg(short = 'C', long, default_value = ".", global = true)]
    directory: PathBuf,
    /// Color terminal output.
    #[arg(long, global = true, value_enum, default_value_t = ColorChoice::Auto)]
    color: ColorChoice,
    #[command(subcommand)]
    command: Option<Command>,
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
    /// Write a draft concept and link it from the pack index.
    New {
        pack: String,
        /// Bundle-relative path, e.g. rules/default (.md optional).
        path: String,
        #[arg(long = "type", short = 't', default_value = "Rule")]
        kind: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, short, default_value = "")]
        body: String,
    },
    /// List local and imported packs offline.
    #[command(visible_alias = "ls")]
    List {
        #[arg(long)]
        json: bool,
    },
    /// Read an index or concept, its origin and its direct references.
    Show {
        pack: String,
        #[arg(default_value = "index.md")]
        path: String,
        #[arg(long)]
        json: bool,
    },
    /// Validate pack structure, metadata, schema and links.
    Lint(Lint),
    /// Compare content across packs for duplicates, overlap and possible conflicts.
    Check(Check),
    #[cfg(feature = "ingest")]
    /// Turn local evidence into a draft with expert review and owner approval.
    Ingest(ingest::Args),
    /// Import packs and their dependencies from Git. Omit names to choose interactively.
    Add {
        repository: String,
        packs: Vec<String>,
        #[arg(long)]
        branch: Option<String>,
    },
    /// Replace imports from their origins, discarding local edits and additions.
    Sync {
        /// Fetch and validate; show what would change without writing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Delete an import and its unshared dependencies, including local edits.
    Remove { name: String },
    /// Restore an interrupted workspace transaction when its files are unambiguous.
    Recover,
    /// Try a 90-day threshold review in a disposable offline workspace.
    Demo(ReportOptions),
}

#[derive(clap::Args)]
struct Lint {
    /// Inspect a standalone bundle without applying workspace policy.
    #[arg(conflicts_with = "pack")]
    path: Option<PathBuf>,
    /// Limit workspace checks to named packs (repeatable), keeping project policy.
    #[arg(long, value_name = "NAME")]
    pack: Vec<String>,
    #[command(flatten)]
    report: ReportOptions,
}

#[derive(clap::Args)]
#[command(
    after_help = "By default, locally authored packs are checked against every installed pack.\n\
    Findings are ranked: possible conflicts, observations against rules, duplicates, then overlap,\n\
    each by similarity. Exit 0: checked, findings are advice. 1: invalid documents. 2: not checked.\n\n\
    Examples:\n  gnosis check -o llm\n  gnosis check --pack billing --against archive\n  \
    gnosis check --candidate draft.md --replaces billing/rules/retention.md"
)]
struct Check {
    /// Compare a draft .md file or bundle against installed packs instead.
    #[arg(long, value_name = "PATH")]
    candidate: Option<PathBuf>,
    /// Exclude a draft's previous version, not equal text in other documents.
    #[arg(long, requires = "candidate", value_name = "PACK/PATH.md")]
    replaces: Option<String>,
    /// Check these packs (repeatable). With --candidate, same as --against.
    #[arg(long, value_name = "NAME")]
    pack: Vec<String>,
    /// Compare only with these packs (repeatable). Default: all installed packs.
    #[arg(long, value_name = "NAME")]
    against: Vec<String>,
    /// Show at most N findings, most important first; 0 shows all.
    #[arg(long, value_name = "N", default_value_t = workspace::DEFAULT_LIMIT)]
    limit: usize,
    #[command(flatten)]
    report: ReportOptions,
}

fn lint(root: &Path, mut args: Lint, ui: Ui) -> Result<ExitCode> {
    args.pack.sort();
    args.pack.dedup();
    let base = args
        .path
        .as_ref()
        .map_or(root.to_owned(), |path| root.join(path));
    let (documents, diagnostics) = if args.pack.is_empty() {
        workspace::lint(root, args.path)?
    } else {
        workspace::lint_packs(root, &args.pack)?
    };
    let report = workspace::DraftCheck {
        diagnostics,
        coverage: workspace::Coverage {
            packs: args.pack,
            documents,
            ..Default::default()
        },
        ..Default::default()
    };
    render_report(report, args.report.format(), ui, false, &base)
}

/// `base` is the directory that diagnostic paths are relative to.
fn render_report(
    report: workspace::DraftCheck,
    format: Format,
    ui: Ui,
    analysis: bool,
    base: &Path,
) -> Result<ExitCode> {
    let lines = report::lines(base, &report.diagnostics);
    let count = report.coverage.documents;
    let (outcome, code) = if report
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error)
    {
        ("failed", 1)
    } else if count == 0 || (analysis && report.coverage.queries == 0) {
        ("not_checked", 2)
    } else if report.truncated {
        ("limited", 0)
    } else if !report.findings.is_empty() {
        ("review", 0)
    } else {
        ("passed", 0)
    };
    if matches!(format, Format::Json | Format::Llm) {
        let complete =
            count != 0 && (!analysis || report.coverage.queries != 0) && !report.truncated;
        report::machine(format, &report, analysis, outcome, complete, &lines);
    } else if format == Format::Md {
        report::md(&report, analysis, outcome, &lines);
    } else {
        if analysis {
            ui.analysis(&report, &lines);
        } else {
            if !report.coverage.packs.is_empty() {
                println!("Packs: {}", report.coverage.packs.join(", "));
            }
            ui.diagnostics(&report.diagnostics, &lines);
        }
        let warnings = report
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count();
        match code {
            2 => println!("Nothing to check. Add a typed Markdown concept with a body."),
            1 => println!(
                "{}",
                ui.paint("1;31", "Check failed. Resolve the errors above.")
            ),
            _ if warnings != 0 => {
                println!("{}, no blocking errors.", count_label(warnings, "warning"))
            }
            _ if !analysis => ui.done(&format!(
                "Checked {}: passed",
                count_label(count, "document")
            )),
            _ => (),
        }
    }
    Ok(ExitCode::from(code))
}

fn document(path: &str) -> String {
    // Packs store a lowercase suffix; accept `.MD` as typed.
    let stem = match path.get(path.len().saturating_sub(3)..) {
        Some(suffix) if suffix.eq_ignore_ascii_case(".md") => &path[..path.len() - 3],
        _ => path,
    };
    format!("{stem}.md")
}

fn demo(ui: Ui, format: Format) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let human = format == Format::Human;
    if human {
        println!("{}\n", ui.title("On day 90, is this loan in default?"));
    }
    let run = |args: &[&str]| -> Result<()> {
        let example = args
            .iter()
            .map(|s| {
                if s.contains(' ') {
                    format!("{s:?}")
                } else {
                    s.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        if human {
            println!("{}", ui.paint("2", &format!("$ gnosis {example}")));
        }
        let mut child = std::process::Command::new(std::env::current_exe()?);
        if !human && args[0] != "check" {
            child.stdout(std::process::Stdio::null());
        }
        let status = child
            .current_dir(dir.path())
            .env("GNOSIS_CACHE_DIR", dir.path().join("cache"))
            .args(["--color", if ui.0 { "always" } else { "never" }])
            .args(args)
            .status()?;
        ensure!(status.success(), "demo command failed: {status}");
        if human {
            println!();
        }
        Ok(())
    };
    run(&["create", "risk", "--owner", "Risk"])?;
    run(&[
        "new",
        "risk",
        "rules/default",
        "--body",
        "Retail loans default after more than 90 days.",
    ])?;
    let draft = gnosis_core::concept::template(
        "Rule",
        "Default",
        "Retail loans default after at least 90 days.",
    )?;
    std::fs::write(dir.path().join("draft.md"), draft)?;
    if human {
        run(&["check", "--candidate", "draft.md"])
    } else {
        run(&[
            "check",
            "--candidate",
            "draft.md",
            "--output",
            format.to_possible_value().unwrap().get_name(),
        ])
    }
}

fn run(cli: Cli, ui: Ui) -> Result<ExitCode> {
    let root = cli.directory.as_path();
    // A mistyped -C must not look like an empty workspace.
    ensure!(root.is_dir(), "no such directory: {}", root.display());
    let Some(command) = cli.command else {
        ui.list(&workspace::list(root)?, true);
        return Ok(ExitCode::SUCCESS);
    };
    match command {
        Command::Demo(options) => demo(ui, options.format())?,
        Command::Create {
            name,
            owner,
            description,
        } => {
            workspace::create(root, &name, &owner, &description)?;
            ui.done(&format!("Created gnosis/{name}/index.md"));
            ui.hint(&format!("Next: gnosis new {name} rules/example"));
        }
        Command::New {
            pack,
            path,
            kind,
            title,
            body,
        } => {
            let path = document(&path);
            let title = title.unwrap_or_else(|| {
                let label = path
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .trim_end_matches(".md")
                    .replace('-', " ");
                let mut chars = label.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().to_string() + chars.as_str())
                    .unwrap_or_default()
            });
            workspace::add_concept(root, &pack, &path, &kind, &title, &body)?;
            ui.done(&format!(
                "Created gnosis/{pack}/{path} and linked it from index.md"
            ));
            ui.hint("Edit the draft, then run gnosis lint.");
        }
        Command::List { json } => {
            let packs = workspace::list(root)?;
            if json {
                println!(
                    "{}",
                    json!({"schema_version":1,"operation":"list","packs":packs})
                );
            } else {
                ui.list(&packs, false);
            }
        }
        Command::Show { pack, path, json } => {
            let page = workspace::show(root, &pack, &document(&path))?;
            if json {
                println!(
                    "{}",
                    json!({"schema_version":1,"operation":"show","pack":pack,"document":page})
                );
            } else {
                ui.page(&page);
            }
        }
        Command::Lint(args) => return lint(root, args, ui),
        Command::Check(mut args) => {
            if args.candidate.is_some() {
                args.against.append(&mut args.pack);
            }
            for names in [&mut args.pack, &mut args.against] {
                names.sort();
                names.dedup();
            }
            let report = workspace::analyze(
                root,
                &workspace::Selection {
                    candidate: args.candidate.as_deref(),
                    packs: &args.pack,
                    against: &args.against,
                    replaces: args.replaces.as_deref(),
                    limit: args.limit,
                },
            )?;
            return render_report(report, args.report.format(), ui, true, root);
        }
        #[cfg(feature = "ingest")]
        Command::Ingest(args) => return ingest::run(root, args, ui.0),
        Command::Add {
            repository,
            packs,
            branch,
        } => {
            ensure!(
                !packs.is_empty() || (io::stdin().is_terminal() && io::stdout().is_terminal()),
                "specify one or more packs: gnosis add <repository> <pack>..."
            );
            let added = workspace::add(root, &repository, branch.as_deref(), packs, |offers| {
                ui.pick(offers)
            })?;
            if added.is_empty() {
                println!("Cancelled. Nothing changed.");
            } else {
                ui.done(&format!(
                    "Added {}. Sync replaces local edits to imports.",
                    added.join(", ")
                ));
            }
        }
        Command::Sync { dry_run } => {
            let changed = if dry_run {
                workspace::preview_sync(root)?
            } else {
                workspace::sync(root)?
            };
            if changed.is_empty() {
                ui.done("Up to date.");
            } else if dry_run {
                println!(
                    "Would install, replace or remove {} including local edits. Nothing changed.",
                    changed.join(", ")
                );
            } else {
                ui.done(&format!("Updated {}", changed.join(", ")));
            }
        }
        Command::Remove { name } => {
            let dependencies = workspace::remove(root, &name)?;
            ui.done(&match dependencies.as_slice() {
                [] => format!("Removed {name}"),
                [one] => format!("Removed {name} and its dependency {one}"),
                more => format!("Removed {name} and its dependencies {}", more.join(", ")),
            });
        }
        Command::Recover => {
            if workspace::recover(root)? {
                ui.done("Recovered the workspace. Review the changes before continuing.");
            } else {
                ui.done("No interrupted transaction.");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let stdout = Ui(ui::color(cli.color, io::stdout().is_terminal()));
    let stderr = Ui(ui::color(cli.color, io::stderr().is_terminal()));
    let format = match &cli.command {
        Some(Command::Lint(args)) => args.report.format(),
        Some(Command::Check(args)) => args.report.format(),
        Some(Command::Demo(options)) => options.format(),
        _ => Format::Human,
    };
    let operation = match &cli.command {
        Some(Command::Lint(_)) if format != Format::Human => Some("lint"),
        Some(Command::Check(_) | Command::Demo(_)) if format != Format::Human => Some("check"),
        Some(Command::Show { json: true, .. }) => Some("show"),
        Some(Command::List { json: true }) => Some("list"),
        _ => None,
    };
    run(cli, stdout).unwrap_or_else(|error| {
        if format == Format::Md {
            println!("# Gnosis {}: incomplete\n\n{}", operation.unwrap_or("lint"), report::markdown(&format!("{error:#}")));
        } else if let Some(operation) = operation {
            println!("{}", json!({
                "operation":operation, "schema_version":report::schema_version(operation), "outcome":"incomplete",
                "coverage":{"documents":0,"complete":false}, "diagnostics":[], "error":format!("{error:#}")
            }));
        } else {
            eprintln!("{} {}", stderr.paint("1;31", "error:"), ui::plain(&format!("{error:#}")));
        }
        ExitCode::from(2)
    })
}
