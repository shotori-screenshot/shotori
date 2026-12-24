//! Render each frame directly from the master SVG, including ICO frames.
use anyhow::{Result, ensure};
use std::{fs, path::Path, process::Command};
pub fn generate(dir: &Path) -> Result<()> {
    let png = |size: u32| dir.join(format!("shotori-{size}.png"));
    for size in [16, 20, 24, 32, 48, 64, 96, 128, 192, 256, 512, 1024] {
        let n = size.to_string();
        ensure!(
            Command::new("rsvg-convert")
                .args(["-w", &n, "-h", &n])
                .arg(dir.join("shotori.svg"))
                .arg("-o")
                .arg(png(size))
                .status()?
                .success(),
            "Failed to render {size}px"
        );
    }
    let sizes = [16, 24, 32, 48, 64, 128, 256];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut frames = Vec::new();
    for size in sizes {
        let frame = fs::read(png(size))?;
        // ICO encodes a 256px dimension as zero.
        ico.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend(u32::try_from(frame.len())?.to_le_bytes());
        ico.extend(u32::try_from(6 + sizes.len() * 16 + frames.len())?.to_le_bytes());
        frames.extend(frame);
    }
    ico.extend(frames);
    fs::write(dir.join("shotori.ico"), ico)?;
    Ok(())
}
