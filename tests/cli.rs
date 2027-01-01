use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn cli(root: &Path, args: &[&str], expected: i32) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_infocas"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(expected), "{out:?}");
    out
}

fn report(out: Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn self_scan_exercises_the_real_parser_graph_and_ci_contract() {
    let r = report(cli(
        Path::new(env!("CARGO_MANIFEST_DIR")),
        &[
            ".",
            "--strict",
            "--no-git",
            "--max-cyclic-files",
            "0",
            "--json",
            "-",
        ],
        0,
    ));
    assert_eq!(r["metrics"]["cyclic_files"], 0);
    assert!(r["tests"]["mixed_files"].as_u64().unwrap() >= 2);
    assert!(r["tests"]["cases"].as_u64().unwrap() >= 10);
    assert!(r["network"]["depth"].as_u64().unwrap() >= 3);
    let files = &r["files"];
    assert!(r["edges"].as_array().unwrap().iter().any(|e| {
        let path = |key: &str| &files[e[key].as_u64().unwrap() as usize]["path"];
        path("from") == "src/main.rs" && path("to") == "src/analysis.rs"
    }));
}

#[test]
fn ci_compares_reports_and_keeps_diagnostics_on_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("a.ts"), "import './b';").unwrap();
    fs::write(
        root.join("b.ts"),
        "export type X = [number: number, string: string];",
    )
    .unwrap();
    fs::write(
        root.join("b.test.ts"),
        "import './b';\nit('works', () => {});",
    )
    .unwrap();
    cli(root, &["--json", "initial.json", "--no-git", "--strict"], 0);
    fs::write(root.join("b.ts"), "import './a';\nexport const x = 1;").unwrap();
    let r = report(cli(
        root,
        &[
            "--baseline",
            "initial.json",
            "--no-git",
            "--json",
            "-",
            "--markdown",
            "report.md",
            "--dot",
            "graph.dot",
            "--fractal",
        ],
        1,
    ));
    assert_eq!(r["violations"].as_array().unwrap().len(), 2);
    assert_eq!(r["metrics"]["cyclic_files"], 2);
    assert_eq!(r["network"]["depth"], 1);
    assert_eq!(r["network"]["average_path"], 1.);
    assert_eq!(r["change"]["edges_per_file_before"], 0.5);
    assert_eq!(r["change"]["edges_per_file_now"], 1.0);
    assert_eq!(r["structure"]["production_edges"], 2);
    assert!(
        fs::read_to_string(root.join("graph.dot"))
            .unwrap()
            .contains("style=dashed")
    );
    assert!(
        fs::read_to_string(root.join("report.md"))
            .unwrap()
            .contains("## CI checks failed")
    );
    cli(root, &["--no-git", "--max-fan-out", "0"], 1);
    cli(
        root,
        &["--baseline", "initial.json", "--language", "typescript"],
        2,
    );
    cli(root, &["--min-test-ratio", "0.5", "--no-git"], 0);
}

#[test]
fn filters_and_out_of_line_rust_tests() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for dir in [
        "vendor",
        "node_modules",
        "dist",
        "target",
        "generated",
        "build",
        "ignored",
    ] {
        fs::create_dir(root.join(dir)).unwrap();
        fs::write(root.join(dir).join("fake.rs"), "broken").unwrap();
    }
    fs::write(root.join(".gitignore"), "ignored/\n").unwrap();
    fs::write(root.join("bindings.rs"), "// @generated\nbroken").unwrap();
    fs::write(
        root.join("lib.rs"),
        "pub fn value() {}\n#[cfg(test)]\nmod checks;",
    )
    .unwrap();
    fs::write(
        root.join("checks.rs"),
        "#[test] fn works() { crate::value(); }",
    )
    .unwrap();
    let r = report(cli(root, &["--strict", "--json", "-", "--no-git"], 0));
    assert_eq!(r["files"].as_array().unwrap().len(), 2);
    assert_eq!(r["generated_skipped"], 1);
    assert_eq!(r["tests"]["test_files"], 1);
    assert_eq!(r["tests"]["test_lines"], 3);
    assert_eq!(r["structure"]["production_edges"], 0);
    assert_eq!(r["edges"][0]["test"], true);
}

#[test]
fn missing_inputs_and_incomplete_parsing_are_explicit() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    cli(root, &["--no-git"], 2);
    fs::write(root.join("bad.rs"), "fn x(").unwrap();
    fs::write(root.join("bad.ts"), "const = ;").unwrap();
    let r = report(cli(root, &["--strict", "--json", "-"], 1));
    assert_eq!(r["warnings"].as_array().unwrap().len(), 2);
    assert!(r["history"].is_null());
    cli(root, &["--json", "out", "--markdown", "out"], 2);
}

#[test]
fn git_history_distinguishes_mixed_files_and_co_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["init", "-q"]);
    fs::write(root.join("feature space.rs"), "pub fn go() {}").unwrap();
    fs::write(root.join("tests.rs"), "#[test] fn check() {}").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "first"]);
    fs::write(root.join("feature space.rs"), "pub fn grow() {}").unwrap();
    fs::write(root.join("mixed.rs"), "fn go() {}\n#[test] fn check() {}").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "second"]);
    let r = report(cli(root, &["--json", "-"], 0));
    assert_eq!(r["history"]["commits"], 2);
    assert_eq!(r["history"]["production_commits"], 2);
    assert_eq!(r["history"]["together"], 1);
    assert_eq!(r["history"]["mixed_file_commits"], 1);
    assert_eq!(r["files"][0]["touches"], 2);
    assert_eq!(
        report(cli(root, &["--json", "-", "--commits", "1"], 0))["history"]["together"],
        0
    );
}
