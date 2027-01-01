use super::{File, Frontend, Index, Link};
use anyhow::{Context, Result, ensure};
use std::path::{Component, Path};
use tree_sitter::{Node, Parser};

pub struct Script<'a> {
    index: &'a Index,
    js: Parser,
    ts: Parser,
    tsx: Parser,
}

impl<'a> Script<'a> {
    pub fn new(index: &'a Index) -> Result<Self> {
        let mut ts = Parser::new();
        let mut tsx = Parser::new();
        ts.set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())?;
        tsx.set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())?;
        let mut js = Parser::new();
        js.set_language(&tree_sitter_javascript::LANGUAGE.into())?;
        Ok(Self { index, ts, tsx, js })
    }

    fn resolve(&self, path: &Path, spec: &str) -> Option<usize> {
        let spec = spec.split(['?', '#']).next()?;
        if !spec.starts_with('.') {
            return None;
        }
        let mut base = path.parent()?.to_owned();
        for part in Path::new(spec).components() {
            match part {
                Component::Normal(s) => base.push(s),
                Component::ParentDir => {
                    if !base.pop() {
                        return None;
                    }
                }
                Component::CurDir => (),
                _ => return None,
            }
        }
        if let Some(&i) = self.index.get(&base) {
            return Some(i);
        }
        if matches!(
            base.extension().and_then(|s| s.to_str()),
            Some("js" | "jsx" | "mjs" | "cjs")
        ) {
            base.set_extension("");
        }
        for stem in [base.clone(), base.join("index")] {
            for ext in [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"] {
                let mut name = stem.clone().into_os_string();
                name.push(ext);
                if let Some(&i) = self.index.get(Path::new(&name)) {
                    return Some(i);
                }
            }
        }
        None
    }

    fn reference(
        &self,
        path: &Path,
        file: &mut File,
        text: &str,
        source: Option<Node>,
        kind: &'static str,
    ) {
        if let Some(s) = source.filter(|n| n.kind() == "string") {
            let literal = &text[s.byte_range()];
            if literal.len() >= 2
                && let Some(to) = self.resolve(path, &literal[1..literal.len() - 1])
            {
                file.links.insert(Link {
                    to,
                    test: file.test_only,
                    kind,
                });
            }
        }
    }
}

fn is_case(name: &str) -> bool {
    let mut parts = name.split('.');
    matches!(parts.next(), Some("it" | "test" | "fit" | "xit" | "xtest"))
        && parts.all(|part| {
            matches!(
                part,
                "only"
                    | "skip"
                    | "todo"
                    | "concurrent"
                    | "fails"
                    | "each"
                    | "fixme"
                    | "slow"
                    | "sequential"
            )
        })
}

impl Frontend for Script<'_> {
    fn parse(&mut self, path: &Path, text: &str, file: &mut File) -> Result<()> {
        let parser = if file.language == "javascript" {
            &mut self.js
        } else if path.extension().is_some_and(|s| s == "tsx") {
            &mut self.tsx
        } else {
            &mut self.ts
        };
        let tree = parser
            .parse(text, None)
            .context("TypeScript parser cancelled")?;
        let mut cursor = tree.walk();
        loop {
            let node = cursor.node();
            let lines = || node.end_position().row - node.start_position().row + 1;
            match node.kind() {
                "import_statement" | "export_statement" => self.reference(
                    path,
                    file,
                    text,
                    node.child_by_field_name("source"),
                    "import",
                ),
                "call_expression" => {
                    if let Some(func) = node.child_by_field_name("function") {
                        let name = &text[func.byte_range()];
                        if matches!(name, "import" | "require") {
                            self.reference(
                                path,
                                file,
                                text,
                                node.child_by_field_name("arguments")
                                    .and_then(|a| a.named_child(0)),
                                "load",
                            );
                        } else if file.test_only && is_case(name) {
                            let size = if name.ends_with(".each") {
                                node.parent()
                                    .filter(|n| n.kind() == "call_expression")
                                    .map_or(lines(), |n| {
                                        n.end_position().row - n.start_position().row + 1
                                    })
                            } else {
                                lines()
                            };
                            file.cases.push(size);
                        }
                    }
                }
                "interface_declaration" => file.interfaces += 1,
                "class_declaration" | "abstract_class_declaration" => file.types.push(lines()),
                "function_declaration"
                | "generator_function_declaration"
                | "function_expression"
                | "arrow_function"
                | "method_definition" => {
                    file.functions.push(lines());
                    if let Some(params) = node.child_by_field_name("parameters") {
                        let args = &text[params.byte_range()];
                        let constructor = node
                            .child_by_field_name("name")
                            .is_some_and(|n| &text[n.byte_range()] == "constructor");
                        if args.contains("=>") || (constructor && args.contains(':')) {
                            file.injection_candidates += 1
                        }
                    }
                }
                _ => (),
            }
            if cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    ensure!(
                        !tree.root_node().has_error(),
                        "syntax errors, partial script analysis"
                    );
                    return Ok(());
                }
            }
        }
    }
}
