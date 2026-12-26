fn main() {
    println!("cargo:rustc-check-cfg=cfg(leonida_msvc_seh)");
    println!("cargo:rerun-if-changed=src/seh.c");

    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if target_env == "msvc" && target_arch == "x86_64" {
        cc::Build::new()
            .file("src/seh.c")
            .warnings(false)
            .compile("leonida_seh");
        println!("cargo:rustc-cfg=leonida_msvc_seh");
    }
}
