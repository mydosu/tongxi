//! 静态前端资源抽象（Tauri 过渡期走 AssetResolver，S7 支持 include_dir! 嵌入构建产物）。

use std::borrow::Cow;
use std::path::Path;

pub struct Asset {
    pub mime_type: &'static str,
    pub bytes: Cow<'static, [u8]>,
}

pub trait AssetProvider: Send + Sync + 'static {
    fn get(&self, path: &str) -> Option<Asset>;
}

/// 归一化静态资源路径，拦截路径穿越、反斜杠与 NUL 字节。
#[allow(dead_code)]
pub fn normalize_asset_path(raw: &str) -> Option<String> {
    if raw.contains("..") || raw.contains('\\') || raw.contains('\0') {
        return None;
    }
    let trimmed = raw.trim_start_matches('/');
    if trimmed.is_empty() {
        Some("index.html".to_string())
    } else {
        Some(trimmed.to_string())
    }
}

/// 根据文件扩展名返回静态资源 MIME 类型（不区分大小写）。
#[allow(dead_code)]
pub fn mime_type_for(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    match ext.to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

#[cfg(feature = "embedded-assets")]
#[allow(dead_code)]
static DIST_DIR: include_dir::Dir<'static> =
    include_dir::include_dir!("$CARGO_MANIFEST_DIR/../../dist");

/// 编译期嵌入 `dist/` 构建产物的静态资源提供器（由 `embedded-assets` feature 门控）。
#[cfg(feature = "embedded-assets")]
#[allow(dead_code)]
pub struct EmbeddedAssets;

#[cfg(feature = "embedded-assets")]
impl EmbeddedAssets {
    #[allow(dead_code)]
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self)
    }
}

#[cfg(feature = "embedded-assets")]
impl AssetProvider for EmbeddedAssets {
    fn get(&self, path: &str) -> Option<Asset> {
        let normalized = normalize_asset_path(path)?;
        let file = DIST_DIR.get_file(&normalized)?;
        Some(Asset {
            mime_type: mime_type_for(&normalized),
            bytes: Cow::Borrowed(file.contents()),
        })
    }
}

/// 空资源表：供无前端资源的 Core/Gateway 单测与未开启 `embedded-assets` 时兜底使用。
#[derive(Default)]
pub struct EmptyAssets;

impl EmptyAssets {
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self)
    }
}

impl AssetProvider for EmptyAssets {
    fn get(&self, _path: &str) -> Option<Asset> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_asset_path_handles_root_subpaths_and_traversal() {
        assert_eq!(normalize_asset_path("").as_deref(), Some("index.html"));
        assert_eq!(normalize_asset_path("/").as_deref(), Some("index.html"));
        assert_eq!(
            normalize_asset_path("/index.html").as_deref(),
            Some("index.html")
        );
        assert_eq!(
            normalize_asset_path("index.html").as_deref(),
            Some("index.html")
        );
        assert_eq!(
            normalize_asset_path("/assets/index-abc123.js").as_deref(),
            Some("assets/index-abc123.js")
        );
        assert_eq!(
            normalize_asset_path("assets/index-abc123.js").as_deref(),
            Some("assets/index-abc123.js")
        );

        assert_eq!(normalize_asset_path("/../secret"), None);
        assert_eq!(normalize_asset_path("../secret"), None);
        assert_eq!(normalize_asset_path("assets/../secret"), None);
        assert_eq!(normalize_asset_path(r"assets\index.js"), None);
        assert_eq!(normalize_asset_path(r"..\secret"), None);
        assert_eq!(normalize_asset_path("/assets/foo\0.js"), None);
        assert_eq!(normalize_asset_path("\0"), None);
    }

    #[test]
    fn mime_type_for_covers_common_extensions_case_insensitively() {
        assert_eq!(mime_type_for("index.html"), "text/html; charset=utf-8");
        assert_eq!(mime_type_for("INDEX.HTML"), "text/html; charset=utf-8");
        assert_eq!(
            mime_type_for("assets/app.js"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            mime_type_for("assets/worker.MJS"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(mime_type_for("assets/app.css"), "text/css; charset=utf-8");
        assert_eq!(mime_type_for("assets/avatar.webp"), "image/webp");
        assert_eq!(mime_type_for("assets/font.woff2"), "font/woff2");
        assert_eq!(mime_type_for("assets/font.woff"), "font/woff");
        assert_eq!(mime_type_for("assets/font.ttf"), "font/ttf");
        assert_eq!(mime_type_for("logo.SVG"), "image/svg+xml");
        assert_eq!(mime_type_for("icon.png"), "image/png");
        assert_eq!(mime_type_for("photo.jpg"), "image/jpeg");
        assert_eq!(mime_type_for("photo.JPEG"), "image/jpeg");
        assert_eq!(mime_type_for("favicon.ico"), "image/x-icon");
        assert_eq!(mime_type_for("manifest.json"), "application/json");
        assert_eq!(mime_type_for("README"), "application/octet-stream");
        assert_eq!(mime_type_for("archive.bin"), "application/octet-stream");
        assert_eq!(mime_type_for("dir.js/file"), "application/octet-stream");
    }

    #[cfg(feature = "embedded-assets")]
    #[test]
    fn embedded_assets_serves_index_and_blocks_traversal() {
        let assets = EmbeddedAssets::new();
        let root = assets.get("/").expect("dist/index.html 应已嵌入");
        assert_eq!(root.mime_type, "text/html; charset=utf-8");
        let html = std::str::from_utf8(&root.bytes).expect("index.html 应为合法 UTF-8");
        assert!(
            html.to_ascii_lowercase().contains("<!doctype html"),
            "index.html 内容异常"
        );

        assert_eq!(
            assets.get("").expect("空路径应返回 index.html").bytes.as_ref(),
            root.bytes.as_ref()
        );
        assert_eq!(
            assets
                .get("/index.html")
                .expect("/index.html 应返回 index.html")
                .bytes
                .as_ref(),
            root.bytes.as_ref()
        );
        assert_eq!(
            assets
                .get("index.html")
                .expect("index.html 应返回 index.html")
                .bytes
                .as_ref(),
            root.bytes.as_ref()
        );

        assert!(assets.get("/../secret").is_none());
        assert!(assets.get(r"assets\index.js").is_none());
        assert!(assets.get("/assets/bad\0.js").is_none());
        assert!(assets.get("/nonexistent-asset-404.js").is_none());
    }

    #[cfg(feature = "embedded-assets")]
    #[test]
    fn embedded_assets_serves_dist_assets_files() {
        let assets = EmbeddedAssets::new();
        let assets_dir = DIST_DIR
            .get_dir("assets")
            .expect("dist/assets 目录应已嵌入");
        let js_file = assets_dir
            .files()
            .find(|f| f.path().extension().and_then(|e| e.to_str()) == Some("js"))
            .expect("dist/assets 下应存在 JS 产物");
        let css_file = assets_dir
            .files()
            .find(|f| f.path().extension().and_then(|e| e.to_str()) == Some("css"))
            .expect("dist/assets 下应存在 CSS 产物");

        for (file, expected_mime) in [
            (js_file, "text/javascript; charset=utf-8"),
            (css_file, "text/css; charset=utf-8"),
        ] {
            let rel = file.path().to_string_lossy().replace('\\', "/");
            let from_slash = assets
                .get(&format!("/{rel}"))
                .unwrap_or_else(|| panic!("应能读取 /{rel}"));
            assert_eq!(from_slash.mime_type, expected_mime);
            assert_eq!(from_slash.bytes.as_ref(), file.contents());

            let from_rel = assets
                .get(&rel)
                .unwrap_or_else(|| panic!("应能读取 {rel}"));
            assert_eq!(from_rel.mime_type, expected_mime);
            assert_eq!(from_rel.bytes.as_ref(), file.contents());
        }
    }

    #[cfg(feature = "embedded-assets")]
    #[test]
    fn embedded_assets_gateway_init_and_http_static_roundtrip() {
        use crate::core::Core;
        use crate::events::EventBus;
        use crate::shell::NoopShell;
        use std::io::Read;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        use std::time::Duration;
        use tiny_http::{Header, Response, Server};

        let temp_dir = std::env::temp_dir().join(format!(
            "tongxi-web-assets-e2e-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let assets = EmbeddedAssets::new();
        let core = Core::boot(temp_dir.clone(), EventBus::new(), Arc::new(NoopShell)).unwrap();
        let _gateway = crate::remote_gateway::init(&core, assets.clone()).unwrap();

        let assets_dir = DIST_DIR
            .get_dir("assets")
            .expect("dist/assets 目录应已嵌入");
        let js_file = assets_dir
            .files()
            .find(|f| f.path().extension().and_then(|e| e.to_str()) == Some("js"))
            .expect("dist/assets 下应存在 JS 产物");
        let js_rel = js_file.path().to_string_lossy().replace('\\', "/");

        let server = Arc::new(Server::http("127.0.0.1:0").unwrap());
        let addr = server.server_addr().to_ip().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let stop = stop.clone();
            let server = server.clone();
            let assets = assets.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    if let Ok(Some(request)) = server.recv_timeout(Duration::from_millis(50)) {
                        let path = request.url().split('?').next().unwrap_or("/").to_owned();
                        if path.contains("..") || path.contains('\\') || path.contains('\0') {
                            let _ = request
                                .respond(Response::from_string("路径无效").with_status_code(400));
                            continue;
                        }
                        let cache = if path.starts_with("/assets/") {
                            "public, max-age=31536000, immutable"
                        } else {
                            "no-cache"
                        };
                        match assets.get(&path) {
                            Some(asset) => {
                                let mut resp = Response::from_data(asset.bytes.into_owned())
                                    .with_status_code(200);
                                resp.add_header(
                                    Header::from_bytes("Content-Type", asset.mime_type).unwrap(),
                                );
                                resp.add_header(
                                    Header::from_bytes("Cache-Control", cache).unwrap(),
                                );
                                let _ = request.respond(resp);
                            }
                            None => {
                                let _ = request.respond(
                                    Response::from_string("没有这个页面").with_status_code(404),
                                );
                            }
                        }
                    }
                }
            })
        };

        let get = |path: &str| -> (u16, Option<String>, Option<String>, Vec<u8>) {
            let url = format!("http://{addr}{path}");
            match ureq::get(&url).call() {
                Ok(resp) => {
                    let status = resp.status();
                    let ct = resp.header("Content-Type").map(str::to_string);
                    let cc = resp.header("Cache-Control").map(str::to_string);
                    let mut body = Vec::new();
                    resp.into_reader().read_to_end(&mut body).unwrap();
                    (status, ct, cc, body)
                }
                Err(ureq::Error::Status(status, resp)) => {
                    let ct = resp.header("Content-Type").map(str::to_string);
                    let cc = resp.header("Cache-Control").map(str::to_string);
                    let mut body = Vec::new();
                    resp.into_reader().read_to_end(&mut body).unwrap();
                    (status, ct, cc, body)
                }
                Err(e) => panic!("HTTP 请求失败: {e}"),
            }
        };

        let (status, ct, cc, body) = get("/");
        assert_eq!(status, 200);
        assert_eq!(ct.as_deref(), Some("text/html; charset=utf-8"));
        assert_eq!(cc.as_deref(), Some("no-cache"));
        assert_eq!(body, assets.get("/").unwrap().bytes.as_ref());

        let (status, ct, cc, body) = get(&format!("/{js_rel}"));
        assert_eq!(status, 200);
        assert_eq!(ct.as_deref(), Some("text/javascript; charset=utf-8"));
        assert_eq!(cc.as_deref(), Some("public, max-age=31536000, immutable"));
        assert_eq!(body, js_file.contents());

        // ureq 会在客户端按 RFC 3986 归一化 `/../secret`，用原始 TcpStream 测真实路径穿越报文。
        {
            use std::io::Write;
            use std::net::TcpStream;
            let mut stream = TcpStream::connect(addr).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .write_all(b"GET /../secret HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .unwrap();
            let mut raw = String::new();
            stream.read_to_string(&mut raw).unwrap();
            assert!(raw.starts_with("HTTP/1.1 400"), "{raw}");
        }

        let (status, _, _, _) = get("/missing-file.js");
        assert_eq!(status, 404);

        stop.store(true, Ordering::SeqCst);
        worker.join().unwrap();
        core.shutdown();
        core.courier.join_threads();
        drop(core);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
