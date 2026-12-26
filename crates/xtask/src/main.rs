//! Repository maintenance commands, kept outside the application dependency graph.
use anyhow::Result;
use clap::Parser;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

mod design;

#[cfg(any(target_os = "macos", test))]
mod dmg;
mod icons;
#[cfg(target_os = "linux")]
mod perf;
mod rfc;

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

#[derive(Parser)]
enum Task {
    /// Check Capsule motion usage and local design references.
    CheckDesign,
    /// Validate the RFC book and Rust inventory.
    CheckRfc {
        #[arg(long)]
        rendered: bool,
        #[arg(long)]
        test_list: Option<PathBuf>,
    },
    /// Regenerate PNG and ICO assets using rsvg-convert.
    GenerateIcons {
        #[arg(default_value = "assets/app")]
        directory: PathBuf,
    },
    #[cfg(target_os = "macos")]
    DmgLayout(dmg::Layout),
    #[cfg(target_os = "linux")]
    #[command(flatten)]
    Performance(perf::Task),
}

fn main() -> Result<()> {
    match Task::parse() {
        Task::CheckDesign => design::check(),
        Task::CheckRfc {
            rendered,
            test_list,
        } => rfc::check(rendered, test_list.as_deref()),
        Task::GenerateIcons { directory } => icons::generate(&directory),
        #[cfg(target_os = "macos")]
        Task::DmgLayout(layout) => layout.write(),
        #[cfg(target_os = "linux")]
        Task::Performance(task) => task.run(),
    }
}
