//! 开发版按源码所在的工作树起名（见 `src/profile.rs`）：只把工作树目录的名字交给编译，不带整个路径。

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    // <工作树>/crates/fr-core
    let worktree = std::path::Path::new(&manifest)
        .parent()
        .and_then(std::path::Path::parent)
        .and_then(std::path::Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    println!("cargo:rustc-env=KUAI_WORKTREE={worktree}");
    println!("cargo:rerun-if-env-changed=KUAI_RELEASE");
    println!("cargo:rerun-if-changed=build.rs");
}
