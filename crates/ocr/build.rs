fn main() {
    // Distro builds remember the library directory without introducing a
    // load-time dependency on OCR for unrelated commands.
    #[cfg(feature = "system-onnxruntime")]
    match pkg_config::Config::new()
        .cargo_metadata(false)
        .atleast_version("1.24")
        .probe("libonnxruntime")
    {
        Ok(lib) => {
            // pkg-config may omit -L for a default directory such as /usr/lib.
            let dir = lib.link_paths.into_iter().next().or_else(|| {
                pkg_config::get_variable("libonnxruntime", "libdir")
                    .ok()
                    .map(Into::into)
            });
            if let Some(dir) = dir.filter(|d| d.is_absolute()) {
                println!("cargo:rustc-env=SHOTORI_ORT_LIBDIR={}", dir.display());
            } else {
                println!("cargo:warning=No absolute ONNX Runtime library directory found");
            }
        }
        Err(err) => {
            println!("cargo:warning=ONNX Runtime probe failed, using component setup: {err}")
        }
    }
}
