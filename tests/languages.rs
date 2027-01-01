//! Exercise each parser through the public CLI and exported file IDs.
use serde_json::Value;
use std::{fs, process::Command};

fn analyze(sources: &[(&str, &str)]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    for &(path, code) in sources {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, code).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_infocas"))
        .current_dir(dir.path())
        .args([".", "--no-git", "--json", "report.json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: Value =
        serde_json::from_slice(&fs::read(dir.path().join("report.json")).unwrap()).unwrap();
    assert_eq!(report["warnings"], serde_json::json!([]));
    report
}

fn id(report: &Value, path: &str) -> usize {
    report["files"]
        .as_array()
        .unwrap()
        .iter()
        .position(|f| f["path"] == path)
        .unwrap_or_else(|| panic!("missing file {path}"))
}

fn file<'a>(report: &'a Value, path: &str) -> &'a Value {
    &report["files"][id(report, path)]
}

fn assert_edge(report: &Value, from: &str, to: &str, test: bool, kinds: &[&str]) {
    let (source, target) = (id(report, from), id(report, to));
    let edges = report["edges"].as_array().unwrap();
    let edge = edges
        .iter()
        .find(|e| e["from"] == source && e["to"] == target && e["test"] == test)
        .unwrap_or_else(|| panic!("missing {from} -> {to} (test={test}) in {edges:?}"));
    for &kind in kinds {
        assert!(
            edge["kinds"].as_array().unwrap().iter().any(|k| k == kind),
            "missing {kind} on {from} -> {to}: {edge}"
        );
    }
}

#[test]
fn rust_separates_inline_tests_and_merges_import_and_call_evidence() {
    let r = analyze(&[
        (
            "src/lib.rs",
            r#"mod model;
mod io;
use crate::{model::Item, io::send as publish};
pub fn run(item: Item) { publish(item); }

#[cfg(test)]
mod checks {
    #[test]
    fn smoke() { crate::io::ping(); }
}
"#,
        ),
        ("src/model.rs", "pub struct Item;"),
        (
            "src/io.rs",
            "pub fn send(_: crate::model::Item) {}\npub fn ping() {}",
        ),
    ]);
    let lib = file(&r, "src/lib.rs");
    assert_eq!(lib["language"], "rust");
    assert_eq!(lib["test_only"], false);
    assert_eq!(lib["production_lines"], 4);
    assert_eq!(lib["test_lines"], 5);
    assert_eq!(lib["cases"].as_array().unwrap().len(), 1);
    assert_eq!(file(&r, "src/model.rs")["types"], serde_json::json!([1]));
    assert_edge(&r, "src/lib.rs", "src/model.rs", false, &["import"]);
    assert_edge(&r, "src/lib.rs", "src/io.rs", false, &["import", "call"]);
    assert_edge(&r, "src/lib.rs", "src/io.rs", true, &["call"]);
}

#[test]
fn typescript_tsx_and_javascript_resolve_local_scripts_only() {
    let r = analyze(&[
        (
            "ui/view.tsx",
            "import { title } from './data.js';\nexport const View = () => <div>{title}</div>;",
        ),
        ("ui/data.ts", "export const title: string = 'ready';"),
        ("ui/index.ts", "export { View } from './view';"),
        (
            "ui/view.test.ts",
            "import { View } from './index';\nit('renders', () => View());",
        ),
        (
            "server.js",
            "const fs = require('node:fs');\nconst api = require('./api');\n// require('./ui')",
        ),
        ("api/index.js", "module.exports = {};"),
    ]);
    assert_eq!(file(&r, "ui/view.tsx")["language"], "typescript");
    assert_eq!(file(&r, "server.js")["language"], "javascript");
    assert_eq!(file(&r, "ui/view.test.ts")["cases"], serde_json::json!([1]));
    assert_edge(&r, "ui/view.tsx", "ui/data.ts", false, &["import"]);
    assert_edge(&r, "ui/index.ts", "ui/view.tsx", false, &["import"]);
    assert_edge(&r, "ui/view.test.ts", "ui/index.ts", true, &["import"]);
    assert_edge(&r, "server.js", "api/index.js", false, &["load"]);
    assert_eq!(r["edges"].as_array().unwrap().len(), 4);
}

#[test]
fn local_files_and_headers_resolve_relative_to_the_importer() {
    let r = analyze(&[
        (
            "pkg/test_api.py",
            "from .api import run as go\ndef test_run():\n    go()\n",
        ),
        ("pkg/api.py", "def run():\n    pass\n"),
        ("lib/client.rb", "require_relative 'util'\n"),
        ("lib/util.rb", "def run\nend\n"),
        (
            "native/main.c",
            "#include \"api.h\"\nint main(void) { return run(); }\n",
        ),
        ("native/api.h", "int run(void);\n"),
        ("native/lib/app.cpp", "#include \"../model.hpp\"\n"),
        ("native/model.hpp", "class Model {};\n"),
    ]);
    for (language, from, to, test) in [
        ("python", "pkg/test_api.py", "pkg/api.py", true),
        ("ruby", "lib/client.rb", "lib/util.rb", false),
        ("c", "native/main.c", "native/api.h", false),
        ("cpp", "native/lib/app.cpp", "native/model.hpp", false),
    ] {
        assert_eq!(file(&r, from)["language"], language);
        assert_edge(&r, from, to, test, &["import"]);
    }
    assert_eq!(file(&r, "pkg/test_api.py")["cases"], serde_json::json!([2]));
    assert_eq!(file(&r, "lib/util.rb")["functions"], serde_json::json!([2]));
}

#[test]
fn packages_and_namespaces_resolve_after_indexing_the_project() {
    let r = analyze(&[
        ("go.mod", "module example.org/app\n"),
        (
            "cmd/main.go",
            "package main\nimport \"example.org/app/util\"\nfunc main() { util.Run() }\n",
        ),
        ("util/run.go", "package util\nfunc Run() {}\n"),
        (
            "util/run_test.go",
            "package util\nimport \"testing\"\nfunc TestRun(t *testing.T) { Run() }\n",
        ),
        (
            "App.java",
            "import org.lib.Model;\nclass App { Model item; }",
        ),
        (
            "org/lib/Model.java",
            "package org.lib;\npublic class Model {}",
        ),
        ("Client.cs", "using Demo.Core;\nclass Client {}"),
        (
            "Engine.cs",
            "namespace Demo.Core { public class Engine {} }",
        ),
        ("index.php", r"<?php use App\Services\Store;"),
        (
            "src/Services/Store.php",
            r"<?php namespace App\Services; class Store {}",
        ),
    ]);
    for (language, from, to) in [
        ("go", "cmd/main.go", "util/run.go"),
        ("java", "App.java", "org/lib/Model.java"),
        ("csharp", "Client.cs", "Engine.cs"),
        ("php", "index.php", "src/Services/Store.php"),
    ] {
        assert_eq!(file(&r, from)["language"], language);
        assert_edge(&r, from, to, false, &["import"]);
    }
    // A package import must never pull its tests into the production graph.
    assert_eq!(r["edges"].as_array().unwrap().len(), 4);
    assert_eq!(
        file(&r, "util/run_test.go")["cases"],
        serde_json::json!([1])
    );
}
