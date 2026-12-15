# 同席桌面端（GPUI）

v4.0.0 起的桌面界面，替换了原来的 Tauri + WebView2 外壳。同一个进程里直接调 `crates/tongxi-core`，
远程网关继续把 `dist/` 里的网页前端供给手机（构建时用 `embedded-assets` 嵌进 exe）。
界面照网页前端（`src/`）一比一搬过来；以后桌面改了界面，手机那套网页也要跟着改。

```powershell
npm run desktop:build    # 网页前端打包 → cargo build --release --features embedded-assets → 签名并留档到 release\vX.Y.Z\
cd desktop-gpui; cargo test
```

`rust-toolchain.toml` 固定 1.100.1（gpui 需要），只在本目录生效，不动全局 stable。

## 测试版

默认数据目录就是正式版的 `%LOCALAPPDATA%\local.personal.agenthub`，所以测试版一定要换数据目录和网关端口，别和正式版抢库：

```powershell
python desktop-gpui\tools\copy_db.py   # 正式库只读备份成 _tmp\gpui\test-data\hub.db，顺带抄主题
$env:AGENT_HUB_GATEWAY_PORT = '47682'; $env:AGENT_HUB_AUTOCONNECT = '0'
.\desktop-gpui\target\release\local-agent-hub.exe --in-process --data-dir D:\AI\tongxi\_tmp\gpui\test-data
```

其他参数：`--gateway http://地址:端口 --token-db hub.db`（连正在跑的同席网关）、`--db 副本路径`（只读打开库副本）。
设 `AGENT_HUB_GPUI_LOG=文件路径` 才写调试日志。

工具：`tools\gen_ref.py` 用库副本拼出网页同一屏、在 Chromium 里导出计算样式（对数值用）；`tools\mem.ps1` 取内存；
`tools\shot.ps1` 截窗口客户区（PrintWindow，不动鼠标）；`tools\compare.py` 左右拼对照图。
