fn main() {
    println!("cargo:rerun-if-changed=src/macos_open_files.m");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/macos_open_files.m")
            .flag("-fobjc-arc")
            .compile("comic_viewer_macos_open_files");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=Carbon");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-arg=-Wl,-u,_comic_viewer_open_files_init");
    }
}
