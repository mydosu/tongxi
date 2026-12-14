"""只读 online backup 正式库到 _tmp/gpui/hub-copy.db，供 GPUI 小样用。

当前主题（hub.theme）不在库里，在 WebView2 的 localStorage（leveldb）里：复制出来只读扫一遍，
取最后一条写进副本的 metadata（键 gpui_sample_theme）。正式库和 WebView 目录都只读。
"""
import os, pathlib, re, shutil, sqlite3, tempfile
APP = pathlib.Path(os.environ["LOCALAPPDATA"]) / "local.personal.agenthub"
SRC = APP / "hub.db"
DST = pathlib.Path(r"D:\AI\tongxi\_tmp\gpui\hub-copy.db")
DST.unlink(missing_ok=True)
s = sqlite3.connect(f"file:{SRC.as_posix()}?mode=ro", uri=True, timeout=15)
d = sqlite3.connect(str(DST)); s.backup(d); s.close()

theme = None
ls = APP / "webview" / "EBWebView" / "Default" / "Local Storage" / "leveldb"
with tempfile.TemporaryDirectory() as tmp:
    files = sorted(ls.glob("*.ldb")) + sorted(ls.glob("*.log"))  # log 比 ldb 新
    for f in files:
        data = shutil.copy(f, tmp) and pathlib.Path(tmp, f.name).read_bytes()
        for m in re.finditer(rb'\{"id":"[^"]+","veil":\d+(?:\.\d+)?\}', data):
            theme = m.group().decode()
if theme:
    d.execute("insert into metadata(key,value) values('gpui_sample_theme',?) on conflict(key) do update set value=excluded.value", (theme,))
    d.commit()
d.close()
# 新桌面版的「localStorage」（prefs.rs）：把 WebView 里的 hub.theme 迁过去，已有的不覆盖。
if theme:
    import json
    prefs = pathlib.Path(os.environ["LOCALAPPDATA"]) / "tongxi-gpui" / "local-storage.json"
    prefs.parent.mkdir(parents=True, exist_ok=True)
    data = json.loads(prefs.read_text(encoding="utf-8")) if prefs.exists() else {}
    data.setdefault("hub.theme", theme)
    prefs.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")
print("ok", DST.stat().st_size, "theme", theme)
