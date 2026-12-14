# 同席 GPUI 小样

会话列表 + 聊天区的最小 GPUI 窗口，用来量观感、内存、长会话滚动和中文输入法。只读打开正式库的副本，不碰后端。

```powershell
python desktop-gpui\tools\copy_db.py          # 正式库只读备份到 D:\AI\tongxi\_tmp\gpui\hub-copy.db，顺带抄出当前主题
cd desktop-gpui; cargo build --release        # rust-toolchain.toml 固定 1.100.1（gpui-pre 0.3.16 需要），不动全局 stable
.\target\release\tongxi-gpui-sample.exe       # 默认打开消息最多的会话
```

参数：`--db 路径`、`--veil 0-100`（覆盖主题浓淡）、`--scroll-to 条号`、`--autoscroll`（每帧挪一条，底→顶→底，帧时间写日志）、`--switch-test`（自动来回切会话记耗时）。
日志在 `D:\AI\tongxi\_tmp\gpui\sample.log`；`tools\mem.ps1` 取内存，`tools\shot.ps1` 截窗口（PrintWindow，不动鼠标）。
