//! 把产品名和版本号嵌进 Windows 版 kuaid.exe。SignPath 签名时核对这两项（见 CODE_SIGNING_POLICY.md、
//! .signpath/artifact-configurations/）。编 Linux 版（musl）时什么都不做。

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let mut resource = winresource::WindowsResource::new();
    resource
        .set("ProductName", "Kuai")
        .set("ProductVersion", &version)
        .set("FileDescription", "Kuai：常驻程序 kuaid");
    if let Err(err) = resource.compile() {
        // 没装 Windows SDK 时嵌不了，程序照样能用；发版的机器上有，签名时会核对
        println!("cargo:warning=没有嵌入版本信息：{err}");
    }
}
