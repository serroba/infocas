use crate::model::{File, Frontend, Index, Link};
use anyhow::Result;
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
};
use syn::{
    Attribute, Item, UseTree,
    spanned::Spanned,
    visit::{self, Visit},
};

pub struct Rust<'a> {
    index: &'a Index,
    crates: BTreeMap<String, PathBuf>,
    modules: Vec<Vec<(usize, bool)>>,
}

fn crate_root(path: &Path) -> &Path {
    path.ancestors()
        .find(|p| p.ends_with("src"))
        .unwrap_or(Path::new(""))
}
fn module_dir(path: &Path) -> PathBuf {
    if matches!(
        path.file_name().and_then(|s| s.to_str()),
        Some("mod.rs" | "lib.rs" | "main.rs")
    ) {
        path.parent().unwrap().to_owned()
    } else {
        path.with_extension("")
    }
}

impl<'a> Rust<'a> {
    pub fn new(root: &Path, index: &'a Index) -> Self {
        let mut crates = BTreeMap::new();
        for path in index.keys().filter(|p| p.ends_with("lib.rs")) {
            let src = path.parent().unwrap();
            let manifest = root.join(src).parent().unwrap().join("Cargo.toml");
            if let Some(doc) = fs::read_to_string(manifest)
                .ok()
                .and_then(|s| s.parse::<toml::Table>().ok())
            {
                let name = |key: &str| doc.get(key)?.get("name")?.as_str();
                if let Some(name) = name("lib").or_else(|| name("package")) {
                    crates.insert(name.replace('-', "_"), src.to_owned());
                }
            }
        }
        Self {
            index,
            crates,
            modules: vec![vec![]; index.len()],
        }
    }

    pub fn mark_test_modules(&self, files: &mut [File]) {
        let mut queue = VecDeque::new();
        for (i, children) in self.modules.iter().enumerate() {
            for &(child, test) in children {
                if test || files[i].test_only {
                    queue.push_back(child)
                }
            }
        }
        while let Some(i) = queue.pop_front() {
            if !files[i].test_only {
                files[i].test_only = true;
                queue.extend(self.modules[i].iter().map(|&(j, _)| j));
            }
        }
    }
}

struct Visitor<'a> {
    index: &'a Index,
    crates: &'a BTreeMap<String, PathBuf>,
    path: &'a Path,
    dir: PathBuf,
    aliases: BTreeMap<String, usize>,
    modules: &'a mut Vec<(usize, bool)>,
    file: &'a mut File,
    test: bool,
}

impl Visitor<'_> {
    fn lookup(&self, dir: &Path) -> Option<usize> {
        [
            dir.with_extension("rs"),
            dir.join("mod.rs"),
            dir.join("lib.rs"),
            dir.join("main.rs"),
        ]
        .iter()
        .find_map(|p| self.index.get(p).copied())
    }

    fn resolve(&self, parts: &[String], import: bool) -> Option<usize> {
        let first = parts.first()?;
        if !import && let Some(&to) = self.aliases.get(first) {
            return Some(to);
        }
        let root = crate_root(self.path);
        let mut dir = self.dir.clone();
        let mut start = 1;
        let mut fallback = true;
        match first.as_str() {
            "crate" => dir = root.to_owned(),
            "self" => (),
            "super" => {
                dir.pop();
                while parts.get(start).is_some_and(|s| s == "super") {
                    dir.pop();
                    start += 1
                }
            }
            _ if self.crates.contains_key(first) => dir = self.crates[first].clone(),
            _ => {
                if import {
                    dir = root.to_owned()
                }
                start = 0;
                fallback = false;
            }
        }
        let mut best = if fallback { self.lookup(&dir) } else { None };
        for part in &parts[start..] {
            dir.push(part);
            best = self.lookup(&dir).or(best);
        }
        best
    }

    fn link(&mut self, to: usize, kind: &'static str) {
        self.file.links.insert(Link {
            to,
            kind,
            test: self.test,
        });
    }

    fn use_tree(&mut self, tree: &UseTree, parts: &mut Vec<String>) {
        let (name, alias) = match tree {
            UseTree::Group(g) => {
                for item in &g.items {
                    self.use_tree(item, parts)
                }
                return;
            }
            UseTree::Path(p) => {
                parts.push(p.ident.to_string());
                self.use_tree(&p.tree, parts);
                parts.pop();
                return;
            }
            UseTree::Name(n) => (Some(n.ident.to_string()), Some(n.ident.to_string())),
            UseTree::Rename(n) => (Some(n.ident.to_string()), Some(n.rename.to_string())),
            UseTree::Glob(_) => (None, None),
        };
        let len = parts.len();
        if let Some(name) = name
            && name != "self"
        {
            parts.push(name)
        }
        if let Some(to) = self.resolve(parts, true) {
            self.link(to, "import");
            if let Some(mut alias) = alias {
                if alias == "self"
                    && let Some(last) = parts.last()
                {
                    alias = last.clone()
                }
                self.aliases.insert(alias, to);
            }
        }
        parts.truncate(len);
    }

    fn signature(&mut self, sig: &syn::Signature, size: usize) {
        self.file.functions.push(size);
        if !self.test
            && sig.inputs.iter().any(|arg| {
                let syn::FnArg::Typed(arg) = arg else {
                    return false;
                };
                let mut ty = &*arg.ty;
                loop {
                    match ty {
                        syn::Type::Reference(r) => ty = &r.elem,
                        syn::Type::TraitObject(_)
                        | syn::Type::ImplTrait(_)
                        | syn::Type::BareFn(_) => return true,
                        syn::Type::Path(p) => {
                            return sig.generics.type_params().any(|g| {
                                p.path.is_ident(&g.ident)
                                    && (!g.bounds.is_empty() || sig.generics.where_clause.is_some())
                            });
                        }
                        _ => return false,
                    }
                }
            })
        {
            self.file.injection_candidates += 1
        }
    }
}

fn lines(node: &impl Spanned) -> usize {
    let span = node.span();
    span.end().line - span.start().line + 1
}
fn case(attr: &Attribute) -> bool {
    attr.path().segments.last().is_some_and(|s| {
        matches!(
            s.ident.to_string().as_str(),
            "test" | "rstest" | "test_case"
        )
    })
}
fn test_attr(attr: &Attribute) -> bool {
    case(attr)
        || (attr.path().is_ident("cfg")
            && attr.parse_args::<syn::Ident>().is_ok_and(|i| i == "test"))
}
fn attributes(item: &Item) -> &[Attribute] {
    match item {
        Item::Mod(n) => &n.attrs,
        Item::Fn(n) => &n.attrs,
        Item::Use(n) => &n.attrs,
        Item::Struct(n) => &n.attrs,
        Item::Enum(n) => &n.attrs,
        Item::Trait(n) => &n.attrs,
        Item::Impl(n) => &n.attrs,
        Item::Const(n) => &n.attrs,
        Item::Static(n) => &n.attrs,
        Item::Macro(n) => &n.attrs,
        Item::Type(n) => &n.attrs,
        _ => &[],
    }
}

impl<'ast> Visit<'ast> for Visitor<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        let was_test = self.test;
        let attrs = attributes(item);
        if !was_test && attrs.iter().any(test_attr) {
            self.test = true;
            self.file.test_ranges.push(item.span().byte_range());
        }
        match item {
            Item::Fn(f) => {
                let size = lines(f);
                self.signature(&f.sig, size);
                if f.attrs.iter().any(case) {
                    self.file.cases.push(size)
                }
            }
            Item::Struct(_) | Item::Enum(_) => self.file.types.push(lines(item)),
            Item::Trait(_) if !self.test => self.file.interfaces += 1,
            _ => (),
        }
        visit::visit_item(self, item);
        self.test = was_test;
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        self.dir.push(module.ident.to_string());
        if module.content.is_some() {
            let aliases = std::mem::take(&mut self.aliases);
            visit::visit_item_mod(self, module);
            self.aliases = aliases;
        } else if let Some(child) = self.lookup(&self.dir) {
            self.modules.push((child, self.test));
        }
        self.dir.pop();
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.use_tree(&item.tree, &mut vec![]);
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.signature(&item.sig, lines(item));
        visit::visit_impl_item_fn(self, item);
    }
    fn visit_expr_call(&mut self, item: &'ast syn::ExprCall) {
        if let syn::Expr::Path(expr) = &*item.func {
            let parts: Vec<_> = expr
                .path
                .segments
                .iter()
                .map(|p| p.ident.to_string())
                .collect();
            if let Some(to) = self.resolve(&parts, false) {
                self.link(to, "call")
            }
        }
        visit::visit_expr_call(self, item);
    }
    fn visit_path(&mut self, path: &'ast syn::Path) {
        if path.segments.len() > 1 {
            let parts: Vec<_> = path.segments.iter().map(|p| p.ident.to_string()).collect();
            if let Some(to) = self.resolve(&parts, false) {
                self.link(to, "path")
            }
        }
        visit::visit_path(self, path);
    }
}

impl Frontend for Rust<'_> {
    fn parse(&mut self, path: &Path, text: &str, file: &mut File) -> Result<()> {
        let ast = syn::parse_file(text)?;
        file.test_only |= ast.attrs.iter().any(test_attr);
        Visitor {
            index: self.index,
            crates: &self.crates,
            path,
            dir: module_dir(path),
            aliases: BTreeMap::new(),
            modules: &mut self.modules[self.index[path]],
            test: file.test_only,
            file,
        }
        .visit_file(&ast);
        Ok(())
    }
}
