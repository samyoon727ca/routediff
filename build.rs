fn main() {
    println!("cargo::rustc-check-cfg=cfg(release_profile)");
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=PROFILE");
    if std::env::var("PROFILE").as_deref() != Ok("debug") {
        println!("cargo::rustc-cfg=release_profile");
    }
}
