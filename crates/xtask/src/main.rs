//! Repository maintenance commands, kept outside the application dependency graph.
use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;

#[cfg(any(target_os = "macos", test))]
mod dmg;
mod icons;
#[cfg(target_os = "linux")]
mod perf;
mod rfc;

#[derive(Parser)]
enum Task {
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
