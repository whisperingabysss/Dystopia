fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    if target_os == "android" {
        // Ensure libdystopia.so links libc++_shared.so (required by Oboe/cpal C++ runtime)
        println!("cargo:rustc-link-lib=c++_shared");
    }

    #[cfg(target_os = "windows")]
    if target_os == "windows" {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Dystopia");
        res.set("FileDescription", "Dystopia — Lossless Music Player");
        let _ = res.compile();
    }
}
