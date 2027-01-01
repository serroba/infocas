use crate::{
    history::History,
    model::{File, Project, entropy},
    network::{self, Network},
    stats::{self, Distribution, describe},
};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
pub struct Report {
    pub schema: u8,
    pub language_filter: String,
    pub languages: BTreeMap<&'static str, usize>,
    pub generated_skipped: usize,
    pub warnings: Vec<String>,
    pub metrics: Metrics,
    pub network: Network,
    pub structure: Structure,
    pub tests: Tests,
    pub history: Option<History>,
    pub production_bits_per_byte: Option<f64>,
    pub test_bits_per_byte: Option<f64>,
    pub distributions: BTreeMap<&'static str, Distribution>,
    pub production_ids: Vec<usize>,
    pub files: Vec<File>,
    pub edges: Vec<Edge>,
    pub change: Option<Change>,
    pub violations: Vec<String>,
}

/// Observed movement between two snapshots, independent of the
/// cross-sectional fit across directories.
#[derive(Serialize)]
pub struct Change {
    pub files_before: usize,
    pub edges_before: usize,
    pub edges_per_file_before: Option<f64>,
    pub edges_per_file_now: Option<f64>,
}

#[derive(Serialize, Deserialize)]
pub struct Metrics {
    pub max_fan_out: usize,
    pub cyclic_files: usize,
    pub test_ratio: Option<f64>,
}

#[derive(Serialize)]
pub struct Tests {
    pub production_lines: usize,
    pub test_lines: usize,
    pub test_files: usize,
    pub mixed_files: usize,
    pub cases: usize,
    pub cases_per_kloc: Option<f64>,
    pub linked_production_files: usize,
    pub linked_low_fan_out: usize,
    pub other_low_fan_out: usize,
    pub interfaces: usize,
    pub injection_candidates: usize,
}

#[derive(Serialize)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub test: bool,
    pub kinds: Vec<&'static str>,
}

#[derive(Serialize)]
pub struct Hub {
    pub path: String,
    pub fan_in: usize,
    pub fan_out: usize,
    pub dependents: usize,
    pub test_linked: bool,
    pub touches: Option<usize>,
}

#[derive(Serialize)]
pub struct Region {
    pub path: String,
    pub fan_out: usize,
    pub cross_directory: usize,
    pub destinations: usize,
    pub entropy_bits: f64,
}

#[derive(Serialize)]
pub struct Scale {
    pub level: usize,
    pub groups: usize,
    pub internal_edges: usize,
    pub expected_internal: Option<f64>,
}

#[derive(Serialize)]
pub struct Structure {
    pub production_edges: usize,
    pub degree_histogram: BTreeMap<usize, usize>,
    pub shared_targets: usize,
    pub reuse_fraction: Option<f64>,
    pub top_decile_share: Option<f64>,
    pub cross_community_edges: usize,
    pub scales: Vec<Scale>,
    pub scaling_groups: usize,
    pub edge_exponent: Option<f64>,
    pub scaling_r: Option<f64>,
    pub degree_size_r: Option<f64>,
    pub degree_churn_r: Option<f64>,
    pub hubs: Vec<Hub>,
    pub regions: Vec<Region>,
}

pub fn ratio(a: usize, b: usize) -> Option<f64> {
    if b == 0 {
        None
    } else {
        Some(a as f64 / b as f64)
    }
}
fn dir(file: &File) -> &str {
    file.path.rsplit_once('/').map_or(".", |p| p.0)
}

fn hierarchy(files: &[&File], adj: &[Vec<usize>]) -> Vec<Scale> {
    let dirs: Vec<_> = files.iter().map(|f| dir(f)).collect();
    let depth = dirs.iter().map(|d| d.split('/').count()).max().unwrap_or(0);
    let mut scales = vec![];
    for level in 1..=depth {
        let groups: Vec<_> = dirs
            .iter()
            .map(|d| d.split('/').take(level).collect::<Vec<_>>().join("/"))
            .collect();
        let mut counts = BTreeMap::new();
        let mut internal = 0;
        for (i, targets) in adj.iter().enumerate() {
            *counts.entry(&groups[i]).or_insert(0usize) += 1;
            internal += targets.iter().filter(|&&j| groups[i] == groups[j]).count();
        }
        let n = files.len();
        let pairs = counts.values().map(|n| n * (n - 1)).sum();
        scales.push(Scale {
            level,
            groups: counts.len(),
            internal_edges: internal,
            expected_internal: ratio(pairs, n * (n - 1))
                .map(|p| p * adj.iter().map(Vec::len).sum::<usize>() as f64),
        });
    }
    scales
}

fn structure(
    files: &[&File],
    adj: &[Vec<usize>],
    net: &Network,
    linked: &BTreeSet<usize>,
) -> Structure {
    let mut incoming = vec![0; files.len()];
    let mut cross_community_edges = 0;
    let mut regions = vec![];
    let mut directories = BTreeMap::new();
    for (i, targets) in adj.iter().enumerate() {
        let mut counts = BTreeMap::new();
        let mut cross = 0;
        let group = directories.entry(dir(files[i])).or_insert((0usize, 0usize));
        group.0 += 1;
        for &j in targets {
            incoming[j] += 1usize;
            *counts.entry(dir(files[j])).or_insert(0usize) += 1;
            cross += usize::from(dir(files[i]) != dir(files[j]));
            cross_community_edges += usize::from(net.membership[i] != net.membership[j]);
        }
        group.1 += targets.len() - cross;
        regions.push(Region {
            path: files[i].path.clone(),
            fan_out: targets.len(),
            cross_directory: cross,
            destinations: counts.len(),
            entropy_bits: entropy(&counts.into_values().collect::<Vec<_>>()).unwrap_or_default(),
        });
    }
    let points: Vec<_> = directories
        .values()
        .filter(|&&(n, m)| n >= 2 && m > 0)
        .map(|&(n, m)| ((n as f64).ln(), (m as f64).ln()))
        .collect();
    let regression = if points.len() >= 5 {
        stats::regression(&points)
    } else {
        None
    };
    let production_edges = adj.iter().map(Vec::len).sum();
    let mut ranked: Vec<_> = (0..files.len()).collect();
    ranked.sort_by_key(|&i| Reverse((incoming[i], adj[i].len())));
    let head = ranked
        .iter()
        .take(files.len().div_ceil(10))
        .map(|&i| incoming[i])
        .sum();
    let hubs = ranked
        .iter()
        .filter(|&&i| incoming[i] > 0)
        .take(10)
        .map(|&i| Hub {
            path: files[i].path.clone(),
            fan_in: incoming[i],
            fan_out: adj[i].len(),
            dependents: network::impact(adj, i),
            test_linked: linked.contains(&i),
            touches: files[i].touches,
        })
        .collect();
    let mut degree_histogram = BTreeMap::new();
    let mut size = vec![];
    let mut churn = vec![];
    for (i, f) in files.iter().enumerate() {
        let degree = incoming[i] + adj[i].len();
        *degree_histogram.entry(degree).or_default() += 1;
        size.push((degree as f64, f.production_lines as f64));
        if let Some(t) = f.touches {
            churn.push((degree as f64, t as f64))
        }
    }
    Structure {
        production_edges,
        degree_histogram,
        shared_targets: incoming.iter().filter(|&&n| n >= 2).count(),
        reuse_fraction: ratio(
            incoming.iter().map(|&n| n.saturating_sub(1)).sum(),
            production_edges,
        ),
        top_decile_share: ratio(head, production_edges),
        cross_community_edges,
        scales: hierarchy(files, adj),
        scaling_groups: points.len(),
        edge_exponent: regression.map(|v| v.0),
        scaling_r: regression.map(|v| v.1),
        degree_size_r: stats::regression(&size).map(|v| v.1),
        degree_churn_r: stats::regression(&churn).map(|v| v.1),
        hubs,
        regions,
    }
}

pub fn analyze(
    project: Project,
    history: Option<History>,
    language_filter: String,
    fractal: bool,
) -> Report {
    let files = project.files;
    let mut languages = BTreeMap::new();
    let mut modules = BTreeMap::new();
    let mut production_ids = vec![];
    let mut dense = vec![None; files.len()];
    let mut references = BTreeMap::new();
    let mut linked = BTreeSet::new();
    for (id, file) in files.iter().enumerate() {
        *languages.entry(file.language).or_default() += 1;
        *modules.entry(dir(file)).or_insert(0) += file.production_lines + file.test_lines;
        if !file.test_only {
            if file.test_lines > 0 || !file.cases.is_empty() {
                linked.insert(production_ids.len());
            }
            dense[id] = Some(production_ids.len());
            production_ids.push(id);
        }
        for link in &file.links {
            let test = file.test_only || link.test;
            references
                .entry((id, link.to, test))
                .or_insert_with(Vec::new)
                .push(link.kind);
        }
    }
    let mut adj = vec![vec![]; production_ids.len()];
    let mut edges = vec![];
    for ((from, to, test), kinds) in references {
        if let Some(target) = dense[to] {
            if test {
                linked.insert(target);
            } else if let Some(source) = dense[from] {
                adj[source].push(target)
            }
        }
        edges.push(Edge {
            from,
            to,
            test,
            kinds,
        });
    }
    let production: Vec<_> = production_ids.iter().map(|&i| &files[i]).collect();
    let network = network::analyze(&adj, fractal);
    let structure = structure(&production, &adj, &network, &linked);
    let cases = files.iter().map(|f| f.cases.len()).sum();
    let production_lines = files.iter().map(|f| f.production_lines).sum();
    let test_lines = files.iter().map(|f| f.test_lines).sum();
    let low = |linked_group: bool| {
        adj.iter()
            .enumerate()
            .filter(|(i, deps)| deps.len() <= 2 && linked.contains(i) == linked_group)
            .count()
    };
    let tests = Tests {
        production_lines,
        test_lines,
        test_files: files.len() - production.len(),
        mixed_files: production
            .iter()
            .filter(|f| f.test_lines > 0 || !f.cases.is_empty())
            .count(),
        cases,
        cases_per_kloc: ratio(cases * 1000, production_lines),
        linked_production_files: linked.len(),
        linked_low_fan_out: low(true),
        other_low_fan_out: low(false),
        interfaces: files.iter().map(|f| f.interfaces).sum(),
        injection_candidates: files.iter().map(|f| f.injection_candidates).sum(),
    };
    let distributions = BTreeMap::from([
        (
            "files",
            describe(files.iter().map(|f| f.production_lines + f.test_lines)),
        ),
        ("directories", describe(modules.into_values())),
        (
            "functions",
            describe(files.iter().flat_map(|f| f.functions.iter().copied())),
        ),
        (
            "types",
            describe(files.iter().flat_map(|f| f.types.iter().copied())),
        ),
        (
            "test cases",
            describe(files.iter().flat_map(|f| f.cases.iter().copied())),
        ),
        (
            "degree",
            describe(
                structure
                    .degree_histogram
                    .iter()
                    .flat_map(|(&k, &v)| std::iter::repeat_n(k, v)),
            ),
        ),
    ]);
    let metrics = Metrics {
        max_fan_out: adj.iter().map(Vec::len).max().unwrap_or(0),
        cyclic_files: network.cyclic_files,
        test_ratio: ratio(test_lines, production_lines),
    };
    Report {
        schema: 1,
        language_filter,
        languages,
        generated_skipped: project.generated_skipped,
        warnings: project.warnings,
        metrics,
        network,
        structure,
        tests,
        history,
        production_bits_per_byte: entropy(&project.production_bytes),
        test_bits_per_byte: entropy(&project.test_bytes),
        distributions,
        production_ids,
        files,
        edges,
        change: None,
        violations: vec![],
    }
}
