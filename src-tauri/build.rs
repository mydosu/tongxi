fn main() {
    if std::env::var_os("CARGO_FEATURE_EMBEDDED_ASSETS").is_some() {
        println!("cargo:rerun-if-changed=../dist");
    }
    tauri_build::build()
}
