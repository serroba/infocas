//! Shared facts passed from language parsers to the analyzer.
use anyhow::Result;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
#[derive(Serialize, Default)]
pub struct File {
    pub path: String,
    pub language: &'static str,
    pub test_only: bool,
    pub production_lines: usize,
    pub test_lines: usize,
    pub production_bits_per_byte: Option<f64>,
    pub test_bits_per_byte: Option<f64>,
    pub functions: Vec<usize>,
    pub types: Vec<usize>,
    pub cases: Vec<usize>,
    pub interfaces: usize,
    pub injection_candidates: usize,
    pub touches: Option<usize>,
    #[serde(skip)]
    pub links: BTreeSet<Link>,
    #[serde(skip)]
    pub test_ranges: Vec<std::ops::Range<usize>>,
}

#[derive(PartialOrd, Ord, PartialEq, Eq)]
pub struct Link {
    pub to: usize,
    pub test: bool,
    pub kind: &'static str,
}

pub struct Project {
    pub files: Vec<File>,
    pub warnings: Vec<String>,
    pub generated_skipped: usize,
    pub production_bytes: [usize; 256],
    pub test_bytes: [usize; 256],
}

pub type Index = BTreeMap<PathBuf, usize>;
pub trait Frontend {
    fn parse(&mut self, path: &Path, text: &str, file: &mut File) -> Result<()>;
}

pub fn entropy(counts: &[usize]) -> Option<f64> {
    let n = counts.iter().sum::<usize>() as f64;
    (n > 0.).then(|| {
        counts
            .iter()
            .filter(|&&x| x > 0)
            .map(|&x| {
                let p = x as f64 / n;
                -p * p.log2()
            })
            .sum()
    })
}

pub fn syntax_check(mut node: tree_sitter::Node, language: &str) -> Result<()> {
    if node.has_error() {
        loop {
            let mut cursor = node.walk();
            let Some(child) = node.children(&mut cursor).find(|n| n.has_error()) else {
                break;
            };
            node = child;
        }
        let loc = node.start_position();
        anyhow::bail!(
            "{}:{}: incomplete {language} parse near {}",
            loc.row + 1,
            loc.column + 1,
            node.kind()
        );
    }
    Ok(())
}
