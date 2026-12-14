//! 静态前端资源抽象（Tauri 过渡期走 AssetResolver，S7 改用 include_dir! 嵌入构建产物）。

use std::borrow::Cow;

pub struct Asset {
    pub mime_type: &'static str,
    pub bytes: Cow<'static, [u8]>,
}

pub trait AssetProvider: Send + Sync + 'static {
    fn get(&self, path: &str) -> Option<Asset>;
}

/// 空资源表：供无前端资源的 Core/Gateway 单元测试使用。
#[cfg(test)]
pub struct EmptyAssets;

#[cfg(test)]
impl EmptyAssets {
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self)
    }
}

#[cfg(test)]
impl AssetProvider for EmptyAssets {
    fn get(&self, _path: &str) -> Option<Asset> {
        None
    }
}
