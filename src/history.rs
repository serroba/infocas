//! A bounded read of the Git log. File names are NUL separated, including on
//! platforms where Git would otherwise quote non-ASCII paths.
use crate::frontend::File;
use serde::Serialize;
use std::{collections::HashMap, path::Path, process::Command};

#[derive(Default, Serialize)]
pub struct History {
    pub commits: usize,
    pub production_commits: usize,
    pub test_commits: usize,
    pub together: usize,
    pub mixed_file_commits: usize,
}

pub fn read(root: &Path, files: &mut [File], limit: usize) -> Option<History> {
    if limit == 0 {
        return None;
    }
    let output = Command::new("git")
        .current_dir(root)
        .args([
            "--no-pager",
            "log",
            "--no-merges",
            "--no-renames",
            "--no-color",
            "--no-show-signature",
            &format!("-n{limit}"),
            "--format=%x00%H",
            "-z",
            "--name-only",
            "--relative",
            "--",
            ".",
        ])
        .output()
        .ok()?;
    if !output.status.success() || output.stdout.is_empty() {
        return None;
    }
    let mut index: HashMap<_, _> = files
        .iter_mut()
        .map(|f| {
            f.touches = Some(0);
            (f.path.clone(), f)
        })
        .collect();
    let mut result = History::default();
    let data = String::from_utf8_lossy(&output.stdout);
    for record in data.split("\0\0").filter(|s| !s.is_empty()) {
        let (mut prod, mut test, mut mixed) = (false, false, false);
        result.commits += 1;
        for name in record.trim_start_matches('\0').split('\0').skip(1) {
            let name = name.strip_prefix('\n').unwrap_or(name);
            if let Some(f) = index.get_mut(name) {
                *f.touches.as_mut().unwrap() += 1;
                if f.test_only {
                    test = true
                } else if f.test_lines > 0 || !f.cases.is_empty() {
                    mixed = true
                } else {
                    prod = true
                }
            }
        }
        result.production_commits += usize::from(prod);
        result.test_commits += usize::from(test);
        result.together += usize::from(test && prod);
        result.mixed_file_commits += usize::from(mixed);
    }
    Some(result)
}
