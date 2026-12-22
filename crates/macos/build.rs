fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/native.m");
        cc::Build::new()
            .file("src/native.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("shotori_mac");
        for framework in [
            "AppKit",
            "CoreGraphics",
            "ScreenCaptureKit",
            "ServiceManagement",
            "UserNotifications",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
