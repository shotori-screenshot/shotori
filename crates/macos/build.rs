fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/native.m");
        println!("cargo:rerun-if-changed=src/record.m");
        println!("cargo:rerun-if-changed=src/screen.h");
        cc::Build::new()
            .file("src/native.m")
            .file("src/record.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("shotori_mac");
        for framework in [
            "AppKit",
            "CoreGraphics",
            "ScreenCaptureKit",
            "CoreMedia",
            "CoreVideo",
            "VideoToolbox",
            "UserNotifications",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
