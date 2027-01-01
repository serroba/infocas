# infocas

Explore a software project as an evolving network. **infocas** is a Rust CLI that reads source files and optional local Git history. It reports where reuse concentrates, which boundaries changes can cross, and where tests may constrain those changes. It never builds or runs the project being analyzed.

## Quick start

Build with a current stable Rust toolchain and a C/C++ compiler for the bundled Tree-sitter grammars. Git is optional for analysis.

```sh
cargo build --release --locked
./target/release/infocas .
./target/release/infocas /path/to/project --language rust --commits 100
./target/release/infocas . --fractal --json target/report.json \
  --markdown target/report.md --dot target/graph.dot
```

For a command on your PATH, use `cargo install --locked --path .`. Run `infocas --help` for all options. Output paths are relative to the working directory. Create parent directories first. Files at the requested destinations are replaced. `--json -` reserves stdout for JSON. To render DOT with Graphviz, run `dot -Tsvg target/graph.dot -o target/graph.svg`.

## What to look for

Imagine a small interface used by 40 files. Each caller can reuse one implementation. A change to its contract may also force 40 callers to adapt. The first effect can reduce work per feature. The second can raise coordination costs. The graph makes both effects visible, even when the interface itself is tiny.

Start with a change you expect to make.

1. **Find the shared boundary.** Inspect the top hubs. Compare direct users, all transitive dependents, and recent Git touches. A stable utility and a frequently edited contract can have similar fan-in and different consequences.
2. **Trace its feedback.** Look for tests that directly reference the hub, small cases, and tests changing with production. Local tests express selection pressure by rejecting changes that break an example. Interfaces and injected collaborators can make those examples cheaper to write. A test suite that mostly reaches highly connected files may instead require coordinated setup.
3. **Check containment.** Look for cyclic groups and files reaching many directories. A tightly connected module may keep a change local. A cycle spanning multiple boundaries can make independent changes harder. Inspect the actual imports before deciding to refactor.
4. **Repeat after a change.** Compare two reports. During development of infocas, its own scan found a four-file cycle between the scanner and the language adapters. Moving their shared facts and trait into a separate module reduced the cyclic file count from four to zero while peak fan-out stayed at four.

Files and declarations are proxies for the information structures a project pays to create and maintain. Functionality, human effort, energy, test quality and developer intent are unobserved. An analysis can suggest where to look for sublinear savings or superlinear overhead. It cannot establish a scaling law or prove that a team practices TDD.

## CI and evolution

Without explicit checks, metrics are informational. Start with one project-specific constraint, such as keeping an acyclic network acyclic.

```sh
infocas . --strict --max-cyclic-files 0 --json current.json
infocas . --max-fan-out 20 --min-test-ratio 0.25
```

The numbers in the second example are illustrative. A high test-line ratio can reflect verbose fixtures. A high fan-out can be appropriate at a composition root.

For a comparison, save a report on the reference revision and keep it available outside the checkout. Analyze the candidate with the same root, language selection and analyzer version.

```sh
# Reference revision
infocas . --no-git --json ../reference.json
# Candidate revision
infocas . --no-git --baseline ../reference.json --json candidate.json
```

The baseline shows production files, edges and edges per file for both snapshots. Rising edges per file during growth means dependencies grew proportionally faster than files over this interval. Two observations cannot establish a long-term trend. Compare snapshots with the same scope and inspect changes in detected languages and warnings.

| Check | Failure condition |
| --- | --- |
| `--max-cyclic-files N` | More than N production files participate in cycles |
| `--max-fan-out N` | A production file depends on more than N other production files |
| `--min-test-ratio R` | Test lines divided by production lines falls below R or is undefined |
| `--baseline FILE` | Either maximum fan-out or cyclic file count increases, or a defined reference test ratio decreases or becomes undefined |
| `--strict` | Any scan or parser warning |

Explicit limits and baseline checks apply together. Exit code **0** means no violations, **1** means checks failed and reports were still written, **2** indicates invalid input, incompatible schema or filter, or an execution error. JSON includes a `violations` array. A baseline can be sensitive to a single added line, so select explicit thresholds when that sensitivity would be distracting.

This repository's [workflow](.github/workflows/ci.yml) runs formatting, Clippy, tests and a strict self-scan with zero cyclic files allowed. It retains the JSON report for 14 days. It skips Git analysis because a shallow checkout gives misleading co-change counts.

## How the measurements work

### Dependency network

Each file is a vertex. An edge points from the file **using** a dependency to the file **providing** it. Repeated references are merged by source, destination and test role. Self-edges and external dependencies are excluded. DOT shows test-origin edges dashed. Production metrics exclude test-only vertices and test-origin edges so adding test imports cannot inflate production coupling.

| Signal | Definition and interpretation |
| --- | --- |
| Degree | Fan-in plus fan-out. Reciprocal links count in both directions. The JSON histogram includes isolates when present. |
| Clustering | Mean fraction of neighbor pairs connected in the simple undirected projection. Vertices with fewer than two neighbors contribute zero. |
| Mean path | Directed shortest paths over reachable non-self pairs. Above 512 production files a fixed-seed sample of 512 sources bounds cost. |
| Communities | Greedy multilevel Louvain-style optimization on the undirected projection. Modularity Q compares internal links to a degree-based null model. Isolates form singleton groups. |
| Depth and cycles | Collapse strongly connected components and count components on the longest directed path. A cyclic group contains two or more files. Its size need not equal the length of a simple cycle. |
| Reuse | A shared target has at least two incoming edges. The reuse fraction counts incoming edges beyond the first per target, divided by all edges. The top decile uses the ceiling of 10% of files ranked by fan-in. |
| Change impact | Reverse reachability excluding the hub itself, computed for up to ten hubs. It estimates potential exposure to a contract change. |
| Fractal dimension | `--fractal` greedily covers the largest weak component with disjoint balls in descending degree order. Radii double from one. Fit the negative log-log slope of box count vs width 2r+1 only with at least four distinct counts above one. The cover is approximate and often has too few scales. |
| Correlations | Pearson r of total degree with production lines and Git commit touches. Constant inputs give no estimate. |

Directory prefixes give a second hierarchy independent of detected communities. For group sizes nᵢ among N files, uniform mixing without self-links predicts an internal fraction of Σ nᵢ(nᵢ−1) / [N(N−1)]. Excess internal edges suggest localization. This simple comparison ignores differences in degree and language.

For at least five immediate parent directories with two or more production files and at least one internal edge, fit log(internal edges) against log(files) with an intercept. A slope below one suggests fewer internal links per file in larger groups. Above one suggests denser coordination. This cross-sectional estimate omits disconnected groups and can miss externalized costs. Consult cross-community links and the baseline comparison too.

### Tests, history and information

- File sizes count nonblank lines including comments. Directory sizes aggregate immediate files. Function, method, class, Rust struct/enum and test sizes use inclusive syntax spans. Nested declarations can overlap. Component sizes cover both test and production files.
- Test paths include common test directories, `e2e`, `test_*`, `*_test`, `*.test.*`, `*.spec` stems and common test class names. Rust also separates `#[test]`, qualified test attributes and simple `#[cfg(test)]` items, including external test modules. A physical line containing both roles counts once as production.
- Case counts use framework and syntax conventions. A parameterized declaration can represent many executions. Density is cases per thousand production lines. A production file is test-linked if it contains test code or has an incoming test reference. The low fan-out comparison uses at most two dependencies. It cannot see indirect coverage or black-box CLI tests.
- Interface declarations and Rust traits indicate possible seams. Rust parameters with explicit trait bounds, trait objects or function pointers and script callbacks or typed constructors are injection candidates. Counts are language-dependent and may include unrelated signatures.
- Git inspects the latest 200 non-merge commits under the root by default. Only current file paths match. Renames are not followed. Co-change means at least one production-only and one test-only file in the same commit. Mixed-file touches are counted separately because paths cannot reveal which lines changed. Use `--commits N` or `--no-git`.
- Shannon byte entropy is measured separately for production and test text, in bits per byte. Structural entropy uses the distribution of a file's outgoing dependencies across target directories. Zero bits can describe either two links to one module or a hundred links into one large directory. Check fan-out alongside entropy. Broad spread can be deliberate orchestration.

### Heavy tails

Summaries include zeros. The lognormal fit uses positive observations and the mean and population standard deviation of their logs. The Pareto tail starts at the upper quartile, lowering the cutoff if needed to retain 30 samples, with xmin at least two and at least fourfold range. The approximate density exponent is α = 1 + n / Σ ln[x / (xmin − 0.5)]. The survival exponent is α − 1.

Both fits require 30 observations and five distinct values on their respective supports. The Kolmogorov–Smirnov gap compares empirical and rounded model CDFs at occupied bin boundaries. A gap at most min(0.10, 1.36/√n) is labeled plausible. This is a descriptive screen using the same data to fit and assess parameters. It supplies no calibrated p-value. Both fits can pass because their supports differ. A plausible tail alone is insufficient evidence for a scale-free network.

## Languages and limits

The default scans all supported languages. Use the exact filter below with `--language`. Resolution is static and best-effort. Dynamic dispatch, cross-process calls, reflection, macro expansion and most custom build mappings are outside the model.

| Filter | Local dependencies recognized |
| --- | --- |
| `rust` | syn parses grouped and aliased imports, qualified paths and direct calls. Conventional module paths, inline scopes and library names from Cargo manifests. Bare module declarations describe containment. Custom `#[path]`, conditional builds, wildcard expansion and type inference are incomplete. |
| `typescript`, `javascript` | Relative imports, type imports, re-exports, literal require and dynamic imports, index files, TSX/JSX and common JS-to-TS extensions. No tsconfig aliases. |
| `python` | Imports and from-imports via relative paths, package initializers and unique path suffixes. |
| `go` | go.mod module paths to production files in the imported package. |
| `java` | Declared packages, matching class filenames, wildcard and static imports. |
| `c`, `cpp` | Local includes and unambiguous header suffixes. The C++ filter also includes .h files. |
| `csharp` | Using directives mapped to declared namespaces. |
| `php` | Simple namespace use statements matched to conventional class file paths. |
| `ruby` | Literal require and require_relative calls. |

Package-wide expansion can overstate coupling. Grammar recovery can produce partial results. Other unresolved references are omitted, so a warning-free scan still requires judgment. The scanner skips hidden paths, ignore rules, symlinks, common build/vendor/generated directories, declaration files, minified files and recognized generated headers. Analysis holds source text in memory and reads local manifests without invoking package managers.

## JSON and development

Schema 1 uses indices into `files` for `edges[].from` and `edges[].to`. Network arrays use compact production indices. Resolve index i through `files[production_ids[i]]`. `network.membership[i]` identifies its community and `network.cyclic_groups` lists groups of these compact indices. Undefined estimates are null. An empty distribution has n=0 with zero placeholders. Reports include file paths and structure, so review them before sharing.

To add a language, register extensions and the filter in [the scanner](src/frontend/mod.rs). Implement [Frontend](src/model.rs) or extend the existing Tree-sitter visitors. Emit local file IDs and evidence kinds, then add positive and negative cases to [the language fixtures](tests/languages.rs).

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
cargo run --locked -- . --no-git --strict --max-cyclic-files 0
```

## License

infocas is licensed under the [Apache License, Version 2.0](LICENSE).
