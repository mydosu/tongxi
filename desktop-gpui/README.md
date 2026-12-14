# 同席 GPUI 小样

把现在的「项目成员会话」那一屏（侧栏 + 会话页，v3.9.15 扁平化之后的样子）原样搬到 GPUI，量观感、内存、长会话滚动和中文输入法。
只读打开正式库的副本，不碰后端。结构和文字照 `src/main.ts`、`project_agent_view.ts`、`agent_transcript.ts`，数值照三份 CSS
在 Chromium 里算出来的计算样式（`tools/gen_ref.py`）。

```powershell
python desktop-gpui\tools\copy_db.py          # 正式库只读备份到 D:\AI\tongxi\_tmp\gpui\hub-copy.db，顺带抄出当前主题
cd desktop-gpui; cargo build --release        # rust-toolchain.toml 固定 1.100.1（gpui-pre 0.3.16 需要），不动全局 stable
.\target\release\tongxi-gpui-sample.exe       # 默认打开消息最多的项目成员会话（3906 条）
```

参数：`--open 会话id`（打开某个项目成员会话）、`--veil 0-100`（覆盖主题浓淡）、`--scroll-to 条号`、`--autoscroll`（每帧挪一条，底→顶→底，帧时间写日志）、
`--switch-test`（自动来回切会话记耗时）、`--db 路径`。日志在 `D:\AI\tongxi\_tmp\gpui\sample.log`。

工具：`tools\gen_ref.py` 用同一份副本拼出同一屏的静态 DOM、加载真实 CSS 用 Chromium 渲染，导出计算样式和位置（对数值用）；
`tools\mem.ps1` 取内存；`tools\shot.ps1` 截窗口客户区（PrintWindow，不动鼠标）；`tools\compare.py` 左右拼对照图。
