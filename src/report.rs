use crate::analysis::{Report, ratio};
use std::fmt::Write;

fn num(x: Option<f64>) -> String {
    x.map_or_else(|| "n/a".into(), |x| format!("{x:.3}"))
}
fn pct(x: Option<f64>) -> String {
    x.map_or_else(|| "n/a".into(), |x| format!("{:.1}%", x * 100.))
}

pub fn render(r: &Report, markdown: bool, fractal: bool) -> String {
    let mut out = String::new();
    let h = if markdown { "## " } else { "" };
    let bullet = if markdown { "- " } else { "  " };
    macro_rules! line {($($arg:tt)*)=>{writeln!(out,$($arg)*).unwrap()}}
    let t = &r.tests;
    let n = &r.network;
    let s = &r.structure;
    let count = r.production_ids.len();
    let edges = s.production_edges;
    let languages = r
        .languages
        .iter()
        .map(|(k, v)| format!("{v} {k}"))
        .collect::<Vec<_>>()
        .join(", ");
    line!(
        "{}infocas · {} files · {}",
        if markdown { "# " } else { "" },
        r.files.len(),
        languages
    );
    line!("\n{h}Production network\n");
    line!(
        "{bullet}{count} files, {edges} directed dependencies, {} communities (Q {:.3})",
        n.communities,
        n.modularity
    );
    line!(
        "{bullet}Clustering {:.3}, mean reachable path {} ({} sources), dependency depth {}",
        n.clustering,
        num(n.average_path),
        n.path_sources,
        n.depth
    );
    line!(
        "{bullet}{} files in {} cyclic groups, largest group {}. Peak fan-out {}",
        n.cyclic_files,
        n.cyclic_groups.len(),
        n.largest_cycle,
        r.metrics.max_fan_out
    );
    if let Some(group) = n.cyclic_groups.iter().max_by_key(|g| g.len()) {
        let paths = group
            .iter()
            .take(4)
            .map(|&i| r.files[r.production_ids[i]].path.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        line!(
            "{bullet}Inspect together · {paths}{}",
            if group.len() > 4 { " …" } else { "" }
        );
    }
    if fractal {
        line!(
            "{bullet}Greedy box dimension {} across {} scales (exploratory)",
            num(n.box_dimension),
            n.box_counts.len()
        );
    }
    line!(
        "{bullet}Degree correlation · size {} · Git touches {}",
        num(s.degree_size_r),
        num(s.degree_churn_r)
    );
    line!("\n{h}Component sizes · nonblank file lines, declaration spans and total degree\n");
    for name in [
        "files",
        "directories",
        "functions",
        "types",
        "test cases",
        "degree",
    ] {
        let d = &r.distributions[name];
        if d.n > 0 {
            line!(
                "{bullet}{name} · n {} · median {:.1} · p90 {} · max {} · {}",
                d.n,
                d.median,
                d.p90,
                d.max,
                d.fit_label()
            );
        }
    }
    line!("\n{h}Tests as feedback\n");
    line!(
        "{bullet}{} test / {} production lines ({}), {} test files, {} mixed",
        t.test_lines,
        t.production_lines,
        num(r.metrics.test_ratio),
        t.test_files,
        t.mixed_files
    );
    line!(
        "{bullet}{} cases ({} per production kLOC), {} interfaces, {} injection candidates",
        t.cases,
        num(t.cases_per_kloc),
        t.interfaces,
        t.injection_candidates
    );
    let linked = t.linked_production_files;
    line!(
        "{bullet}Tests link to {linked}/{count} production files. Fan-out ≤ 2 in {} of linked vs {} of other files.",
        pct(ratio(t.linked_low_fan_out, linked)),
        pct(ratio(t.other_low_fan_out, count - linked))
    );
    if let (Some(a), Some(b)) = (
        ratio(t.linked_low_fan_out, linked),
        ratio(t.other_low_fan_out, count - linked),
    ) {
        let observation = if a > b {
            "Low fan-out is more common among test-linked files. Check whether explicit seams help isolate behavior."
        } else if a < b {
            "Tests reach more highly connected files disproportionately. Check whether their setup spans too many boundaries."
        } else {
            "Both groups have the same low fan-out share."
        };
        line!("{bullet}{observation}");
    }
    if let Some(g) = &r.history {
        line!(
            "{bullet}Git · {} of {} production commits also touched tests ({} total commits, {} touching mixed files).",
            g.together,
            g.production_commits,
            g.commits,
            g.mixed_file_commits
        );
    } else {
        line!("{bullet}Git history unavailable or disabled.")
    }
    line!(
        "{bullet}Direct links suggest where tests can constrain changes. Neither coverage nor test-first order is observed."
    );
    line!("\n{h}Reuse and coordination\n");
    line!(
        "{bullet}{} shared targets. {} of edges are extra users beyond the first. The top decile receives {} of edges.",
        s.shared_targets,
        pct(s.reuse_fraction),
        pct(s.top_decile_share)
    );
    line!(
        "{bullet}{} of edges cross communities. Shared dependencies can save implementation work but widen change impact.",
        pct(ratio(s.cross_community_edges, edges))
    );
    if let Some(change) = &r.change {
        line!(
            "{bullet}Since baseline · {} → {count} production files · {} → {edges} dependencies · {} → {} edges per file",
            change.files_before,
            change.edges_before,
            num(change.edges_per_file_before),
            num(change.edges_per_file_now)
        );
    }
    for hub in s.hubs.iter().take(3) {
        line!(
            "{bullet}{} · {} direct users · {} total dependents · {} · {} touches",
            hub.path,
            hub.fan_in,
            hub.dependents,
            if hub.test_linked {
                "test-linked"
            } else {
                "no direct test link"
            },
            hub.touches.map_or_else(|| "n/a".into(), |x| x.to_string())
        );
    }
    for level in s.scales.iter().filter(|l| l.groups > 1).take(5) {
        line!(
            "{bullet}Directory level {} · {} groups · {} internal edges vs {} under uniform mixing",
            level.level,
            level.groups,
            level.internal_edges,
            num(level.expected_internal)
        );
    }
    if let Some(beta) = s.edge_exponent {
        let label = if beta > 1.0 {
            "superlinear"
        } else if beta < 1.0 {
            "sublinear"
        } else {
            "linear"
        };
        line!(
            "{bullet}Internal edges vs files · {label} slope {beta:.2} across {} directories (r {}). A snapshot cannot establish growth over time.",
            s.scaling_groups,
            num(s.scaling_r)
        );
    } else {
        line!(
            "{bullet}Too little variation or too few connected directories to estimate edge scaling."
        )
    }
    line!("\n{h}Information and boundaries\n");
    line!(
        "{bullet}Byte entropy · production {} · tests {} bits/byte. Text diversity and dependency spread measure different properties.",
        num(r.production_bits_per_byte),
        num(r.test_bits_per_byte)
    );
    let mut regions: Vec<_> = s.regions.iter().filter(|x| x.fan_out >= 2).collect();
    regions.sort_by(|a, b| {
        b.entropy_bits
            .total_cmp(&a.entropy_bits)
            .then(b.fan_out.cmp(&a.fan_out))
    });
    for x in regions.iter().filter(|x| x.destinations > 1).take(3) {
        line!(
            "{bullet}Spread · {} · {:.2} bits across {} directories · {} of {} links external",
            x.path,
            x.entropy_bits,
            x.destinations,
            x.cross_directory,
            x.fan_out
        );
    }
    if let Some(x) = regions.iter().rev().find(|x| x.destinations == 1) {
        line!(
            "{bullet}Focused · {} · {} links to one directory (0 bits)",
            x.path,
            x.fan_out
        );
    }
    if let Some(x) = s
        .regions
        .iter()
        .max_by_key(|x| x.fan_out)
        .filter(|x| x.fan_out > 0)
    {
        line!(
            "{bullet}Peak coordination · {} · {} dependencies. Check whether changes require synchronized edits.",
            x.path,
            x.fan_out
        );
    }
    if r.generated_skipped > 0 {
        line!("\nSkipped {} generated files.", r.generated_skipped)
    }
    if !r.warnings.is_empty() {
        line!(
            "\n{h}{} scan warnings · results may be incomplete\n",
            r.warnings.len()
        );
        for warning in r.warnings.iter().take(5) {
            line!("{bullet}{warning}")
        }
    }
    if !r.violations.is_empty() {
        line!("\n{h}CI checks failed\n");
        for violation in &r.violations {
            line!("{bullet}{violation}")
        }
    }
    out
}

pub fn dot(r: &Report) -> String {
    let mut s = String::from("digraph infocas {\n  rankdir=LR;\n");
    for (i, f) in r.files.iter().enumerate() {
        let label = serde_json::to_string(&f.path).unwrap();
        let shape = if f.test_only { "ellipse" } else { "box" };
        writeln!(s, "  f{i} [label={label}, shape={shape}];").unwrap();
    }
    for e in &r.edges {
        let style = if e.test { "dashed" } else { "solid" };
        writeln!(
            s,
            "  f{} -> f{} [style={style}, label=\"{}\"];",
            e.from,
            e.to,
            e.kinds.join(", ")
        )
        .unwrap();
    }
    s.push_str("}\n");
    s
}
