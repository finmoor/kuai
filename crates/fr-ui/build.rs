//! 把看 PDF 的那一页（仓库根的 `web/pdf`，打包在 `web/dist/pdf`）编进界面程序，由本机网页服务给（见
//! `src/pdf_page.rs`）。
//!
//! 生成 `$OUT_DIR/pdf_assets.rs`：`ASSETS` 是（相对路径，内容）的表，打包时压好的带着 `.gz`。没打包过（没装
//! Node）时表是空的，PDF 照旧画一张卡片。发版时（`KUAI_RELEASE=1`）少了它编不过，不悄悄退回卡片。

use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let dist = manifest.join("../../web/dist/pdf");
    // 盯着的目录不存在时 Cargo 每次都当它变了，上面几个界面包跟着重编：先建一个空的
    let _ = std::fs::create_dir_all(&dist);
    println!("cargo:rerun-if-changed={}", dist.display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=KUAI_RELEASE");
    let mut files = Vec::new();
    if let Ok(dist) = dist.canonicalize() {
        collect(&dist, &dist, &mut files);
    }
    files.sort();
    let whole = (files.iter()).any(|(name, _)| name.trim_end_matches(".gz") == "index.html");
    if !whole {
        files.clear();
        if std::env::var("KUAI_RELEASE").as_deref() == Ok("1") {
            panic!("没有看 PDF 的那一页（web/dist/pdf）：先运行 node tools/pack-pdf.mjs");
        }
    }
    let mut out = String::from("static ASSETS: &[(&str, &[u8])] = &[\n");
    for (name, path) in &files {
        out.push_str(&format!("    ({name:?}, include_bytes!({path:?})),\n"));
    }
    out.push_str("];\n");
    let target = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("pdf_assets.rs");
    std::fs::write(target, out).unwrap();
}

/// `dir` 下的全部文件：相对 `root` 的路径（用 `/`）和绝对路径。
fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(root, &path, files);
            continue;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        let name = relative.to_string_lossy().replace('\\', "/");
        // Windows 上规整出来的路径带 `\\?\` 前缀，去掉
        let path = path.to_string_lossy();
        let path = path.strip_prefix(r"\\?\").unwrap_or(&path).to_string();
        files.push((name, path));
    }
}
