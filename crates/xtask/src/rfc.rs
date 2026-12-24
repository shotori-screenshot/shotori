//! Validate navigation, source coverage and examples independently of mdBook.
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

fn collect(root: &Path, dir: &Path, ext: &str, files: &mut BTreeSet<String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            collect(root, &path, ext, files)?
        } else if path.extension().is_some_and(|e| e == ext) {
            files.insert(
                path.strip_prefix(root)?
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
    Ok(())
}

fn inventory(
    expected: &BTreeSet<String>,
    entries: impl Iterator<Item = String>,
    label: &str,
    errors: &mut Vec<String>,
) {
    let mut counts = BTreeMap::new();
    for name in entries {
        *counts.entry(name).or_insert(0) += 1;
    }
    for name in expected {
        let n = counts.remove(name).unwrap_or_default();
        if n != 1 {
            errors.push(format!("Expected one {label} entry for {name}, found {n}"));
        }
    }
    for name in counts.keys() {
        errors.push(format!("Stale entry in {label}: {name}"));
    }
}

pub fn check(rendered: bool, listing: Option<&Path>) -> Result<()> {
    let book = Path::new("docs/rfc/src");
    let mut pages = BTreeSet::new();
    collect(book, book, "md", &mut pages)?;
    pages.remove("SUMMARY.md");
    let summary = fs::read_to_string(book.join("SUMMARY.md"))?;
    let link = Regex::new(r"\[[^\]]+\]\(([^)#]+\.md)(?:#[^)]*)?\)")?;
    let mut errors = Vec::new();
    inventory(
        &pages,
        link.captures_iter(&summary).map(|c| c[1].to_owned()),
        "SUMMARY.md",
        &mut errors,
    );
    let current: BTreeSet<_> = link
        .captures_iter(summary.split_once("# Proposals").map_or(&summary, |p| p.0))
        .map(|c| c[1].to_owned())
        .filter(|p| p != "index.md")
        .collect();
    let mut bodies = BTreeMap::new();
    let mut paths = BTreeSet::new();
    for name in pages {
        let path = book.join(&name);
        paths.insert(path.canonicalize()?);
        bodies.insert(name, fs::read_to_string(path)?);
    }
    let listing = listing.map(fs::read_to_string).transpose()?;
    let filters = Regex::new(r"`cargo test (?:(?:--workspace|-p [a-z0-9_-]+) )?([a-zA-Z0-9_:]+)`")?;
    for (name, body) in &bodies {
        let path = book.join(name);
        for cap in link.captures_iter(body) {
            let target = &cap[1];
            if !target.contains("://")
                && !path
                    .with_file_name(target)
                    .canonicalize()
                    .is_ok_and(|p| paths.contains(&p))
            {
                errors.push(format!("{name}: broken chapter link to {target}"));
            }
        }
        if let Some(list) = &listing {
            for cap in filters.captures_iter(body) {
                if !list
                    .lines()
                    .filter_map(|s| s.strip_suffix(": test"))
                    .any(|s| s.contains(&cap[1]))
                {
                    errors.push(format!(
                        "{name}: cargo test {} matches no registered test",
                        &cap[1]
                    ));
                }
            }
        }
        if rendered {
            let file = Path::new("target/rfc").join(name).with_extension("html");
            let html = fs::read_to_string(&file).with_context(|| file.display().to_string())?;
            for (kind, marker) in [("d2", "data:image/svg+xml;base64,"), ("math", "<math ")] {
                let fence = format!("```{kind}");
                let expected = body.lines().filter(|l| l.trim_end() == fence).count();
                if html.matches(marker).count() != expected {
                    errors.push(format!(
                        "{name}: expected {expected} rendered {kind} blocks"
                    ));
                }
            }
        }
    }
    let mut sources = BTreeSet::new();
    collect(Path::new(""), Path::new("crates"), "rs", &mut sources)?;
    let row = Regex::new(r"(?m)^\| `([^`]+\.rs)` \| \[([^\]]+)\]\(([^)]+)\) \|\r?$")?;
    let mut entries = Vec::new();
    for [path, title, chapter] in row
        .captures_iter(bodies.get("sources.md").context("Missing sources.md")?)
        .map(|c| c.extract().1)
    {
        entries.push(path.to_owned());
        if !current.contains(chapter)
            || !bodies
                .get(chapter)
                .is_some_and(|b| b.lines().next() == Some(&format!("# {title}")))
        {
            errors.push(format!(
                "{path}: expected a current chapter with heading '{title}' in {chapter}"
            ));
        }
    }
    inventory(&sources, entries.into_iter(), "sources.md", &mut errors);
    ensure!(errors.is_empty(), "{}", errors.join("\n"));
    Ok(())
}

#[test]
fn missing_duplicate_and_stale_entries() {
    let mut errors = Vec::new();
    inventory(
        &BTreeSet::from(["a".into(), "b".into()]),
        ["a", "a", "c"].into_iter().map(String::from),
        "index",
        &mut errors,
    );
    assert_eq!(errors.len(), 3);
}
