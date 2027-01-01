//! Tree-sitter adapters for conventional file, package and namespace layouts.
use super::{File, Frontend, Index, Link};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};
use tree_sitter::{Node, Parser};

pub struct Generic<'a> {
    ids: &'a Index,
    parsers: BTreeMap<&'static str, Parser>,
    names: BTreeMap<(&'static str, String), Vec<usize>>,
    pending: Vec<(usize, &'static str, String)>,
}

fn clean(base: &Path, relative: &str) -> Option<PathBuf> {
    let mut path = base.to_owned();
    for part in Path::new(relative).components() {
        match part {
            Component::Normal(s) => path.push(s),
            Component::CurDir => (),
            Component::ParentDir if path.pop() => (),
            _ => return None,
        }
    }
    Some(path)
}

impl<'a> Generic<'a> {
    pub fn new(root: &Path, ids: &'a Index) -> Result<Self> {
        let mut parsers = BTreeMap::new();
        for (lang, grammar) in [
            ("python", tree_sitter_python::LANGUAGE),
            ("go", tree_sitter_go::LANGUAGE),
            ("java", tree_sitter_java::LANGUAGE),
            ("c", tree_sitter_c::LANGUAGE),
            ("cpp", tree_sitter_cpp::LANGUAGE),
            ("csharp", tree_sitter_c_sharp::LANGUAGE),
            ("php", tree_sitter_php::LANGUAGE_PHP),
            ("ruby", tree_sitter_ruby::LANGUAGE),
        ] {
            let mut parser = Parser::new();
            parser.set_language(&grammar.into())?;
            parsers.insert(lang, parser);
        }
        let mut names: BTreeMap<_, Vec<usize>> = BTreeMap::new();
        let mut go_modules = BTreeMap::new();
        for (path, &id) in ids {
            let ext = path.extension().unwrap().to_string_lossy();
            let parent = path.parent().unwrap();
            if ext == "go" {
                for dir in parent.ancestors() {
                    let module = go_modules.entry(dir).or_insert_with(|| {
                        let s = fs::read_to_string(root.join(dir).join("go.mod")).ok()?;
                        s.lines().find_map(|l| {
                            l.trim()
                                .strip_prefix("module ")
                                .map(|v| v.trim().trim_matches('"').to_owned())
                        })
                    });
                    if let Some(name) = module {
                        let full = Path::new(name).join(parent.strip_prefix(dir)?);
                        names
                            .entry((
                                "go",
                                full.to_string_lossy().trim_end_matches('/').to_owned(),
                            ))
                            .or_default()
                            .push(id);
                        break;
                    }
                }
            }
            if matches!(
                ext.as_ref(),
                "py" | "php" | "rb" | "h" | "hpp" | "hh" | "hxx"
            ) {
                for prefix in parent.ancestors() {
                    let suffix = path.strip_prefix(prefix)?.to_string_lossy().into_owned();
                    names.entry(("file", suffix)).or_default().push(id);
                }
            }
        }
        Ok(Self {
            ids,
            parsers,
            names,
            pending: vec![],
        })
    }

    pub fn finish(self, files: &mut [File]) {
        for (from, lang, name) in self.pending {
            if let Some(targets) = self.names.get(&(lang, name)) {
                for &to in targets {
                    if !files[to].test_only {
                        let test = files[from].test_only;
                        files[from].links.insert(Link {
                            to,
                            test,
                            kind: "import",
                        });
                    }
                }
            }
        }
    }

    fn local(&self, path: &Path, spec: &str, relative: bool, file: &mut File) {
        let candidate = clean(path.parent().unwrap(), spec);
        let sibling = candidate.and_then(|p| self.ids.get(&p).copied());
        let absolute = || {
            self.ids.get(Path::new(spec)).copied().or_else(|| {
                let choices = self.names.get(&("file", spec.to_owned()))?;
                (choices.len() == 1).then(|| choices[0])
            })
        };
        if let Some(to) = if relative {
            sibling
        } else {
            sibling.or_else(absolute)
        } {
            file.links.insert(Link {
                to,
                test: file.test_only,
                kind: "import",
            });
        }
    }

    fn python(&self, path: &Path, spec: &str, file: &mut File) {
        let dots = spec.bytes().take_while(|b| *b == b'.').count();
        let name = format!(
            "{}{}",
            "../".repeat(dots.saturating_sub(1)),
            spec[dots..].replace('.', "/")
        );
        for suffix in [".py", "/__init__.py"] {
            self.local(path, &format!("{name}{suffix}"), dots > 0, file);
        }
    }

    fn imports(&mut self, path: &Path, file: &mut File, node: Node, text: &str) {
        let slice = |n: Node| &text[n.byte_range()];
        let raw = slice(node);
        let id = self.ids[path];
        let lang = file.language;
        let stem = path.file_stem().unwrap().to_string_lossy();
        match (lang, node.kind()) {
            ("python", "import_statement" | "import_from_statement") => {
                let module = node
                    .child_by_field_name("module_name")
                    .map(slice)
                    .unwrap_or("");
                if !module.is_empty() && !module.ends_with('.') {
                    self.python(path, module, file)
                }
                let mut cursor = node.walk();
                for name in node.children_by_field_name("name", &mut cursor) {
                    let name = slice(name.child_by_field_name("name").unwrap_or(name));
                    let dot = if module.is_empty() || module.ends_with('.') {
                        ""
                    } else {
                        "."
                    };
                    self.python(path, &format!("{module}{dot}{name}"), file);
                }
            }
            ("c" | "cpp", "preproc_include") => {
                if let Some(p) = node.child_by_field_name("path") {
                    self.local(path, slice(p).trim_matches(['"', '<', '>']), false, file)
                }
            }
            ("go", "import_spec") => {
                if let Some(p) = node.child_by_field_name("path") {
                    self.pending
                        .push((id, lang, slice(p).trim_matches(['"', '`']).to_owned()))
                }
            }
            ("java", "package_declaration") => {
                let package = raw
                    .trim_start_matches("package")
                    .trim_end_matches(';')
                    .trim();
                for name in [format!("{package}.{stem}"), format!("{package}.*")] {
                    self.names.entry((lang, name)).or_default().push(id)
                }
            }
            ("java", "import_declaration") => {
                let name = raw
                    .trim_end_matches(';')
                    .split_whitespace()
                    .last()
                    .unwrap_or("");
                let name = if raw.contains("static ") {
                    name.rsplit_once('.').map_or(name, |p| p.0)
                } else {
                    name
                };
                self.pending.push((id, lang, name.to_owned()));
            }
            ("csharp", "namespace_declaration" | "file_scoped_namespace_declaration") => {
                if let Some(n) = node.child_by_field_name("name") {
                    self.names
                        .entry((lang, slice(n).to_owned()))
                        .or_default()
                        .push(id)
                }
            }
            ("csharp", "using_directive") => {
                if let Some(name) = raw.trim_end_matches(';').split_whitespace().last() {
                    self.pending.push((id, lang, name.to_owned()))
                }
            }
            ("php", "namespace_use_declaration") => {
                if let Some(name) = raw.trim_end_matches(';').split_whitespace().nth(1) {
                    let name = name.trim_start_matches('\\').replace('\\', "/");
                    let mut suffix = name.as_str();
                    loop {
                        let before = file.links.len();
                        self.local(path, &format!("{suffix}.php"), false, file);
                        if file.links.len() != before {
                            break;
                        }
                        if let Some((_, tail)) = suffix.split_once('/') {
                            suffix = tail
                        } else {
                            break;
                        }
                    }
                }
            }
            ("ruby", "call") => {
                if let Some(m) = node.child_by_field_name("method")
                    && matches!(slice(m), "require" | "require_relative")
                    && let Some(arg) = node
                        .child_by_field_name("arguments")
                        .and_then(|n| n.named_child(0))
                        .filter(|n| n.kind() == "string")
                {
                    let name = slice(arg).trim_matches(['\'', '"']).trim_end_matches(".rb");
                    self.local(
                        path,
                        &format!("{name}.rb"),
                        slice(m) == "require_relative",
                        file,
                    );
                }
            }
            _ => (),
        }
    }
}

impl Frontend for Generic<'_> {
    fn parse(&mut self, path: &Path, text: &str, file: &mut File) -> Result<()> {
        let tree = self
            .parsers
            .get_mut(file.language)
            .unwrap()
            .parse(text, None)
            .context("parser cancelled")?;
        let mut cursor = tree.walk();
        loop {
            let n = cursor.node();
            let size = n.end_position().row - n.start_position().row + 1;
            match n.kind() {
                "interface_declaration" | "interface_type" => file.interfaces += 1,
                "class_definition" | "class_declaration" | "class_specifier"
                | "struct_specifier" | "struct_type" | "class" => file.types.push(size),
                "function_definition"
                | "function_declaration"
                | "method_declaration"
                | "method_definition"
                | "method"
                | "singleton_method"
                | "constructor_declaration" => {
                    file.functions.push(size);
                    let name = n
                        .child_by_field_name("name")
                        .map(|v| &text[v.byte_range()])
                        .unwrap_or("");
                    let head = text[n.byte_range()].lines().next().unwrap_or("").trim();
                    if file.test_only
                        && (name.starts_with("test")
                            || name.starts_with("Test")
                            || ["@Test", "[Fact", "[Theory", "[Test", "TEST(", "TEST_F("]
                                .iter()
                                .any(|s| head.starts_with(s)))
                    {
                        file.cases.push(size);
                    }
                }
                "call"
                    if file.test_only
                        && file.language == "ruby"
                        && n.child_by_field_name("method")
                            .is_some_and(|v| matches!(&text[v.byte_range()], "it" | "test")) =>
                {
                    file.cases.push(size)
                }
                _ => (),
            }
            if n.is_named() {
                self.imports(path, file, n, text)
            }
            if cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    ensure!(
                        !tree.root_node().has_error(),
                        "syntax errors, partial {} analysis",
                        file.language
                    );
                    return Ok(());
                }
            }
        }
    }
}
