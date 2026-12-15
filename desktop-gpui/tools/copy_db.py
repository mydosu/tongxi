"""把正式库只读 online backup 成一个测试数据目录（<目录>\\hub.db），顺带抄当前主题，供测试版 --data-dir 用。

用法：python desktop-gpui\\tools\\copy_db.py [目录]，默认 D:\\AI\\tongxi\\_tmp\\gpui\\test-data。
主题取正式版的 local-storage.json；还没换过 GPUI 的库就从 WebView2 的 localStorage（leveldb）里扫。正式库只读。
"""
import json, os, pathlib, re, sqlite3, sys

APP = pathlib.Path(os.environ["LOCALAPPDATA"]) / "local.personal.agenthub"
DST = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else r"D:\AI\tongxi\_tmp\gpui\test-data")
DST.mkdir(parents=True, exist_ok=True)
(DST / "hub.db").unlink(missing_ok=True)
s = sqlite3.connect(f"file:{(APP / 'hub.db').as_posix()}?mode=ro", uri=True, timeout=15)
d = sqlite3.connect(str(DST / "hub.db")); s.backup(d); s.close(); d.close()

prefs = APP / "local-storage.json"
theme = json.loads(prefs.read_text(encoding="utf-8")).get("hub.theme") if prefs.exists() else None
if not theme:
    ls = APP / "webview" / "EBWebView" / "Default" / "Local Storage" / "leveldb"
    for f in sorted(ls.glob("*.ldb")) + sorted(ls.glob("*.log")):  # log 比 ldb 新
        for m in re.finditer(rb'\{"id":"[^"]+","veil":\d+(?:\.\d+)?\}', f.read_bytes()):
            theme = m.group().decode()
if theme:
    (DST / "local-storage.json").write_text(json.dumps({"hub.theme": theme}, ensure_ascii=False, indent=2), encoding="utf-8")
print("ok", DST, (DST / "hub.db").stat().st_size, "theme", theme)
