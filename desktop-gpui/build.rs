#[cfg(windows)]
fn main() {
    println!("cargo:rerun-if-changed=../src-tauri/icons/icon.ico");
    println!("cargo:rerun-if-changed=Cargo.toml");

    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "3.9.15".to_string());
    let mut res = winres::WindowsResource::new();
    res.set_icon("../src-tauri/icons/icon.ico");
    res.set("ProductName", "同席 · Agent Hub");
    res.set("FileDescription", "同席 · Agent Hub");
    res.set("ProductVersion", &version);
    res.set("FileVersion", &version);
    if let Err(err) = res.compile() {
        panic!("编译 Windows PE 资源失败：{err}");
    }
}

#[cfg(not(windows))]
fn main() {}
