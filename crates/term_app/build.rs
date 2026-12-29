fn main() {
    println!("cargo:rerun-if-env-changed=PROFILE");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_OS");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let profile = std::env::var("PROFILE").unwrap_or_default();
    if target_os == "macos" && profile == "release" {
        // Drop the Mach-O dyld export trie on release app binaries for smaller size & faster launch.
        println!("cargo:rustc-link-arg-bin=term-emu=-Wl,-no_exported_symbols");
    }
}
