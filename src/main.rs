mod analysis;
mod frontend;
mod history;
mod model;
mod network;
mod report;
mod stats;

use analysis::{Change, Metrics, Report, ratio};
use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

#[derive(Parser)]
#[command(version,about,long_about=None)]
struct Args {
    /// Root directory to scan
    #[arg(default_value = ".")]
    root: PathBuf,
    /// Restrict scanning to one language
    #[arg(short='l',long,default_value="all",value_parser=clap::builder::PossibleValuesParser::new(frontend::LANGUAGES.iter().copied()))]
    language: String,
    /// Save the machine-readable report, or use - for stdout
    #[arg(long)]
    json: Option<PathBuf>,
    /// Save the human-readable report as Markdown
    #[arg(long)]
    markdown: Option<PathBuf>,
    /// Export a Graphviz dependency graph including dashed test links
    #[arg(long)]
    dot: Option<PathBuf>,
    /// Estimate box dimension on the largest weak component
    #[arg(long)]
    fractal: bool,
    /// Skip Git history
    #[arg(long)]
    no_git: bool,
    /// Maximum number of recent non-merge commits
    #[arg(long, default_value_t = 200)]
    commits: usize,
    /// Fail if cycles or peak fan-out increase, or test ratio decreases
    #[arg(long)]
    baseline: Option<PathBuf>,
    /// Maximum allowed production dependencies of any file
    #[arg(long)]
    max_fan_out: Option<usize>,
    /// Maximum number of production files in dependency cycles
    #[arg(long)]
    max_cyclic_files: Option<usize>,
    /// Minimum test lines per production line
    #[arg(long)]
    min_test_ratio: Option<f64>,
    /// Fail on any scan or parser warning
    #[arg(long)]
    strict: bool,
}

#[derive(Deserialize)]
struct Baseline {
    schema: u8,
    language_filter: String,
    metrics: Metrics,
    production_ids: Vec<usize>,
    structure: BaselineStructure,
}

#[derive(Deserialize)]
struct BaselineStructure {
    production_edges: usize,
}

fn gates(args: &Args, r: &mut Report) -> Result<()> {
    let mut bounds = vec![(
        args.max_fan_out,
        args.max_cyclic_files,
        args.min_test_ratio,
        "limit",
    )];
    if let Some(path) = &args.baseline {
        let previous: Baseline = serde_json::from_slice(
            &fs::read(path).with_context(|| format!("reading baseline {}", path.display()))?,
        )
        .context("invalid baseline report")?;
        ensure!(
            previous.schema == r.schema && previous.language_filter == r.language_filter,
            "baseline must have the same schema and language filter"
        );
        let files_before = previous.production_ids.len();
        let edges_before = previous.structure.production_edges;
        r.change = Some(Change {
            files_before,
            edges_before,
            edges_per_file_before: ratio(edges_before, files_before),
            edges_per_file_now: ratio(r.structure.production_edges, r.production_ids.len()),
        });
        let m = previous.metrics;
        bounds.push((
            Some(m.max_fan_out),
            Some(m.cyclic_files),
            m.test_ratio,
            "baseline",
        ));
    }
    let m = &r.metrics;
    for (fan, cycles, ratio, label) in bounds {
        if let Some(v) = fan
            && m.max_fan_out > v
        {
            r.violations
                .push(format!("fan-out {} exceeds {label} {v}", m.max_fan_out))
        }
        if let Some(v) = cycles
            && m.cyclic_files > v
        {
            r.violations.push(format!(
                "{} cyclic files exceed {label} {v}",
                m.cyclic_files
            ))
        }
        if let Some(v) = ratio {
            ensure!(
                v.is_finite() && v >= 0.0,
                "test ratio must be finite and nonnegative"
            );
            match m.test_ratio {
                Some(x) if x + 1e-12 < v => r
                    .violations
                    .push(format!("test ratio {x:.6} is below {label} {v:.6}")),
                None => r
                    .violations
                    .push("test ratio unavailable without production lines".into()),
                _ => (),
            }
        }
    }
    if args.strict && !r.warnings.is_empty() {
        r.violations
            .push(format!("{} scan warnings", r.warnings.len()))
    }
    Ok(())
}

fn save(path: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    fs::write(path, data).with_context(|| format!("writing {}", path.display()))
}

fn run(args: Args) -> Result<bool> {
    let root = args
        .root
        .canonicalize()
        .with_context(|| format!("opening {}", args.root.display()))?;
    ensure!(root.is_dir(), "expected a project directory");
    let outputs = [&args.json, &args.markdown, &args.dot];
    let mut paths = std::collections::BTreeSet::new();
    for path in outputs.into_iter().flatten().chain(args.baseline.iter()) {
        let absolute = path.canonicalize().unwrap_or(std::path::absolute(path)?);
        ensure!(
            paths.insert(absolute),
            "report outputs and baseline must be different paths"
        );
    }
    let mut project = frontend::scan(&root, &args.language)?;
    let history = history::read(
        &root,
        &mut project.files,
        if args.no_git { 0 } else { args.commits },
    );
    let mut result = analysis::analyze(project, history, args.language.clone(), args.fractal);
    gates(&args, &mut result)?;
    let stdout = args.json.as_deref() == Some(Path::new("-"));
    if !stdout {
        print!("{}", report::render(&result, false, args.fractal))
    }
    if let Some(path) = &args.json {
        if stdout {
            println!("{}", serde_json::to_string_pretty(&result)?)
        } else {
            save(path, serde_json::to_vec_pretty(&result)?)?
        }
    }
    if let Some(path) = &args.markdown {
        save(path, report::render(&result, true, args.fractal))?
    }
    if let Some(path) = &args.dot {
        save(path, report::dot(&result))?
    }
    Ok(result.violations.is_empty())
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("infocas: {e:#}");
            ExitCode::from(2)
        }
    }
}
