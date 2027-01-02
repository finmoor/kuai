//! 把网页端打包好的静态文件（仓库根 `web/dist`，由 `npm run build` 生成）编进 kuaid。
//!
//! 生成 `$OUT_DIR/web_assets.rs`：`ASSETS` 是（相对路径，内容）的表。没有 `web/dist`（没装 Node、
//! 没打包过）时表是空的，网关回一页「此版本未包含网页」，别的照常。发布包由 CI 先打包网页再编。
//!
//! Windows 上嵌进图标和名称：通知区的图标（见 `tray`）、任务管理器和「其他系统托盘图标」里的名字用它们。
//!
//! 另外把 Windows 上主线程的栈加到 8 MB（和 Linux、macOS 一样）。默认的 1 MB 不够调试版解析命令行：
//! 子命令多，一层层的都在栈上。

use std::path::{Path, PathBuf};

fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let icon = "../fr-app/assets/icon.ico";
        println!("cargo:rerun-if-changed={icon}");
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon(icon)
            .set("ProductName", "Kuai")
            .set("FileDescription", "Kuai daemon");
        if let Err(err) = resource.compile() {
            // 没装 Windows SDK 时嵌不了，程序照样能用，只是没有通知区的图标
            println!("cargo:warning=没有嵌入图标：{err}");
        }
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let dist = manifest.join("../../web/dist");
    // 目录不存在时也盯着：以后打包出来了要重新编
    println!("cargo:rerun-if-changed={}", dist.display());
    // 发版时网页在另一台机器上打包，和这里同时开工：编到这一步，等它放好了（这个文件出现）再往下
    if let Some(ready) = std::env::var_os("KUAI_WEB_READY") {
        while !Path::new(&ready).exists() {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    let mut files = Vec::new();
    if let Ok(dist) = dist.canonicalize() {
        collect(&dist, &dist, &mut files);
    }
    files.sort();
    let mut out = String::from("pub static ASSETS: &[(&str, &[u8])] = &[\n");
    for (name, path) in &files {
        out.push_str(&format!("    ({name:?}, include_bytes!({path:?})),\n"));
    }
    out.push_str("];\n");
    let target = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("web_assets.rs");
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
