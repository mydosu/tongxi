"""照 src/main.ts、project_agent_view.ts、agent_transcript.ts 的模板，用库副本的数据拼出「项目群展开、主脑会话打开」
那一屏的静态 DOM，加载真实的 styles.css / agent_transcript.css / theme.css，用 Chromium 渲染，
导出截图和各元素的计算样式、位置（ref.json），给 GPUI 小样逐项对数值。只读副本，不碰正式版。

用法：python tools/gen_ref.py [群聊标题，默认 同席开发] [宽 高，默认 946 818]
"""
import base64, glob, html, json, os, pathlib, re, sqlite3, sys
from datetime import datetime

ROOT = pathlib.Path(__file__).resolve().parents[2]
OUT = pathlib.Path(r"D:\AI\tongxi\_tmp\gpui\ref")
DB = r"D:\AI\tongxi\_tmp\gpui\test-data\hub.db"
GROUP = sys.argv[1] if len(sys.argv) > 1 else "同席开发"
W, H = (int(sys.argv[2]), int(sys.argv[3])) if len(sys.argv) > 3 else (946, 818)
OUT.mkdir(parents=True, exist_ok=True)
esc = lambda s: html.escape(str(s), quote=True)
db = sqlite3.connect(DB)
meta = dict(db.execute("select key, value from metadata"))

NAMES = {"hermes-win": "Hermes", "codex-win": "Codex", "dsh-win": "DSH", "claude-win": "Claude", "opencode-win": "OpenCode", "antigravity-win": "Antigravity", "albion-wsl": "陪伴"}
SUB = {"hermes-win": "Hermes Agent", "codex-win": "Codex CLI", "dsh-win": "DeepSeek Harness", "claude-win": "Claude Code", "opencode-win": "OpenCode", "antigravity-win": "Antigravity"}
NATIVE = ROOT / "crates" / "tongxi-core" / "src" / "native_avatars"


def svg_url(text): return "data:image/svg+xml;base64," + base64.b64encode(text.encode()).decode()
def strip_style(svg): return re.sub(r"<style[\s\S]*?</style>", "", svg, count=1)
def tile(inner): return svg_url(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#ffffff"/><image href="{inner}" x="12" y="12" width="40" height="40"/></svg>')


def native(agent):
    la = os.environ["LOCALAPPDATA"]
    if agent == "codex-win": return svg_url((NATIVE / "codex-color.svg").read_text(encoding="utf-8"))
    if agent == "claude-win": return tile(svg_url((NATIVE / "claudecode-color.svg").read_text(encoding="utf-8")))
    if agent == "antigravity-win": return tile(svg_url((NATIVE / "antigravity-color.svg").read_text(encoding="utf-8")))
    if agent == "hermes-win":
        p = pathlib.Path(la, "hermes", "hermes-agent", "assets", "icon-master.svg")
        return svg_url(strip_style(p.read_text(encoding="utf-8"))) if p.exists() else None
    if agent == "dsh-win":
        hits = glob.glob(la + r"\local.personal.agenthub\managed-services\dsh-win\**\dsh-web-frontend\dist\favicon.svg", recursive=True)
        return tile(svg_url(strip_style(pathlib.Path(hits[0]).read_text(encoding="utf-8")))) if hits else None
    return None


def base(a): return re.sub(r"-(brain|\d+)$", "", a)
def gname(a): return meta.get(f"agent_name:{a}") or NAMES.get(a, a)


def avatar(agent, size=""):
    url = meta.get(f"agent_avatar:{base(agent)}") or native(base(agent))
    if url and url.startswith("color:"):
        return f'<span class="avatar solid {size}" style="background:{url[6:]}" aria-hidden="true">{esc(gname(base(agent))[0])}</span>'
    if url: return f'<span class="avatar albion-portrait {size}" style="background-image:url(\'{url}\')" aria-hidden="true"></span>'
    return f'<span class="avatar {size}" aria-hidden="true">{esc(gname(base(agent))[0])}</span>'


ICONS = {
    "plus": '<path d="M12 5v14M5 12h14"/>', "search": '<circle cx="10.5" cy="10.5" r="6.5"/><path d="m16 16 4 4"/>',
    "group": '<circle cx="9" cy="8" r="3"/><path d="M3 21v-2a6 6 0 0 1 12 0v2M16 5a3 3 0 0 1 0 6m2 4a5 5 0 0 1 3 5"/>',
    "archive": '<path d="M4 8v12h16V8M3 4h18v4H3zM9 12h6"/>', "arrow": '<path d="M5 12h14m-6-6 6 6-6 6"/>',
    "settings": '<rect x="4" y="4" width="16" height="16" rx="4"/><path d="M8 8h8M8 12h8M8 16h5"/>',
    "palette": '<path d="M12 3a9 9 0 1 0 0 18c1.2 0 1.8-.8 1.8-1.7 0-1.2-1-1.6-1-2.6 0-.9.7-1.6 1.6-1.6H17a4 4 0 0 0 4-4C21 6.6 17 3 12 3Z"/><circle cx="7.5" cy="11" r="1"/><circle cx="10" cy="7" r="1"/><circle cx="15" cy="7.5" r="1"/>',
}
def icon(n, cls=""): return f'<svg class="icon {cls}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{ICONS[n]}</svg>'


def md(text):
    """agent_markdown.ts 的同款（不含公式、本机文件链接）。"""
    def inline(line):
        out = []
        for piece in re.split(r"(`[^`]*`)", line):
            if piece.startswith("`") and piece.endswith("`") and len(piece) >= 2: out.append(f"<code>{esc(piece[1:-1])}</code>")
            else: out.append(re.sub(r"\*\*([^*\n]+)\*\*", r"<strong>\1</strong>", esc(piece)))
        return "".join(out)
    out, para, lst, fence, code = [], [], None, None, []
    def flush():
        nonlocal para
        if para: out.append("<p>" + "<br>".join(inline(l) for l in para) + "</p>")
        para = []
    def close():
        nonlocal lst
        if lst: out.append(f"</{lst}>")
        lst = None
    for line in text.split("\n"):
        m = re.match(r"^\s*(`{3,}|~{3,})", line)
        if fence:
            if m and m.group(1)[0] == fence[0] and len(m.group(1)) >= len(fence): out.append(f"<pre><code>{esc(chr(10).join(code))}</code></pre>"); fence, code = None, []
            else: code.append(line)
            continue
        if m: flush(); close(); fence = m.group(1); continue
        it = re.match(r"^\s*(?:([-*+])|\d+[.)])\s+(.+)$", line)
        if it:
            flush(); kind = "ul" if it.group(1) else "ol"
            if lst != kind: close(); lst = kind; out.append(f"<{kind}>")
            out.append(f"<li>{inline(it.group(2))}</li>"); continue
        close()
        if not line.strip(): flush(); continue
        h = re.match(r"^#{1,6}\s+(.+)$", line)
        if h: flush(); out.append(f"<h3>{inline(h.group(1))}</h3>"); continue
        if re.match(r"^>\s?", line): flush(); out.append(f"<blockquote>{inline(re.sub(r'^>\s?', '', line))}</blockquote>"); continue
        para.append(line)
    flush(); close()
    if fence: out.append(f"<pre><code>{esc(chr(10).join(code))}</code></pre>")
    return "".join(out)


def hm(ms): return datetime.fromtimestamp(ms / 1000).strftime("%H:%M")


# ---- 侧栏 ----
gid = db.execute("select id from conversations where title=?", (GROUP,)).fetchone()[0]
ids = [r[0] for r in db.execute("select id from conversations c where archived=0 and not exists (select 1 from project_agent_chats p where p.conversation_id=c.id) order by updated_at desc, rowid desc")]
order = json.loads(meta.get("conversation_order", "[]")); rank = {i: n + 1 for n, i in enumerate(order)}
ids.sort(key=lambda i: rank.get(i, 0))
leader = meta.get("leader_name", "Leader")


def rooms_of(group):
    rows = db.execute("""select agent_id, conversation_id from project_agent_chats where group_conversation_id=? order by case when agent_id like 'codex-win%' then 0 when agent_id like 'hermes-win%' then 1 when agent_id like 'dsh-win%' then 2 else 3 end, agent_id""", (group,)).fetchall()
    members = [r[0] for r in db.execute("select agent_id from members where conversation_id=? order by position", (group,))]
    pref = ["claude-win", "codex-win", "hermes-win", "dsh-win", "opencode-win", "antigravity-win"]
    brain_base = next((a for a in pref if a in members), None)
    rows = [r for r in rows if base(r[0]) in members and (not r[0].endswith("-brain") or r[0] == f"{brain_base}-brain")]
    rows.sort(key=lambda r: not r[0].endswith("-brain"))
    return [(a, c, leader if a.endswith("-brain") else gname(a)) for a, c in rows]


rooms = rooms_of(gid)
def busy_dot(conv):
    st = db.execute("select status from messages where conversation_id=? order by sequence desc limit 1", (conv,)).fetchone()
    return '<i class="project-active-dot"></i>' if st and st[0] == "streaming" else ''
chat_agent, chat_id, chat_name = rooms[0]
items = []
for cid in ids:
    title, kind, updated = db.execute("select title, kind, updated_at from conversations where id=?", (cid,)).fetchone()
    members = [r[0] for r in db.execute("select agent_id from members where conversation_id=? order by position", (cid,))]
    count, preview = db.execute("select count(*), coalesce((select substr(content,1,100) from messages where conversation_id=? order by sequence desc limit 1),'') from messages where conversation_id=?", (cid, cid)).fetchone()
    face = avatar(members[0]) if kind == "direct" else (
        f'<span class="avatar group-avatar paired">{avatar(members[0])}{avatar(members[1])}</span>' if len(members) >= 2 else f'<span class="avatar group-avatar">{icon("group")}</span>')
    if meta.get(f"conversation_avatar:{cid}", "").startswith("data:image"):
        face = f'<span class="avatar albion-portrait group-avatar" style="background-image:url(\'{meta[f"conversation_avatar:{cid}"]}\')" aria-hidden="true"></span>'
    prev = preview or (f"{len(members)} 位成员 · 新的讨论" if kind == "group" else SUB.get(members[0], ""))
    meta_html = f"<span>{hm(updated)}</span>" if count else '<span class="new-dot"></span>'
    row = f'<button class="conversation" data-conversation="{cid}">{face}<span class="conversation-text"><span class="conversation-title">{esc(title)}</span><span class="conversation-preview">{esc(prev)}</span></span><span class="conversation-meta">{meta_html}</span></button>'
    if kind == "group" and cid == gid:
        kids = (f'<button class="project-module-row"><span class="project-module-icon">☷</span><span>团队对话</span></button>'
                f'<button class="project-module-row"><span class="project-module-icon">?</span><span>协作问答</span></button>'
                f'<button class="project-module-row"><span class="project-module-icon">⇄</span><span>{esc(leader)} 任务</span></button>'
                + "".join(f'<button class="project-module-row {"active" if a == chat_agent else ""}">{avatar(a, "project-module-avatar")}<span>{esc(n)}</span>{busy_dot(c)}</button>' for a, c, n in rooms))
        toggle = '<button class="project-expand" aria-expanded="true"><svg viewBox="0 0 16 16" aria-hidden="true"><path d="M6 3.5 10.5 8 6 12.5"/></svg></button>'
        items.append(f'<div class="conversation-item conversation-branch expanded"><div class="conversation-branch-row">{row.replace("class=\"conversation\"", "class=\"conversation active\"")}{toggle}</div><div class="project-subnav">{kids}</div></div>')
    else:
        items.append(f'<div class="conversation-item">{row}</div>')

# ---- 主区：项目成员会话 ----
project = db.execute("select p.name from conversation_projects cp join projects p on p.id=cp.project_id where cp.conversation_id=?", (gid,)).fetchone()[0]
msgs = db.execute("select sender_id, content, created_at, status, thought from messages where conversation_id=? order by sequence desc limit 12", (chat_id,)).fetchall()[::-1]
entries = []
for sender, content, at, status, thought in msgs:
    agent = sender == chat_agent
    label = "你" if sender == "user" else ("同席" if sender == "hub" else (leader if sender.endswith("-brain") else gname(base(sender))))
    cls = "agent-output-entry" if agent else "agent-user-entry" + (" own" if sender == "user" else "")
    atts = []
    m = re.search(r"```tongxi-attachments\n([\s\S]*?)\n```", content)
    if m:
        try: atts = json.loads(m.group(1))
        except Exception: atts = []
        content = (content[:m.start()] + content[m.end():]).strip()
    body = esc(content) if sender == "user" else md(content)
    att_html = ('<div class="message-attachments">' + "".join(f'<button type="button" class="attachment-file"><img alt="" src="{pathlib.Path(a["path"]).as_uri()}"><span>{esc(a["name"])}</span><small>{-(-int(a.get("bytes") or 0)//1024)} KB</small></button>' for a in atts) + '</div>') if atts else ''
    think = f'<details class="thought agent-turn-thought"><summary>已思考</summary><div class="thought-body"></div></details>' if (agent and thought.strip()) else '<details class="thought agent-turn-thought" hidden><summary></summary></details>'
    share = '<button type="button" class="agent-chat-share">分享到团队</button>' if agent and status == "completed" else ""
    live = "正在处理…" if status == "streaming" else ""
    entries.append(f'<article class="agent-transcript-entry {cls}"><header class="agent-turn-meta"><span data-entry-label>{esc(label)}</span><time>{hm(at)}</time><span data-entry-live>{live}</span><span data-entry-control></span></header>{think}<div class="agent-turn-tools"></div><div class="agent-turn-flow" hidden></div><div class="agent-turn-text">{body}</div><div class="agent-turn-attachments">{att_html}</div><div class="agent-turn-actions">{share}</div></article>')

css = "".join(f'<link rel="stylesheet" href="{(ROOT / "src" / f).as_uri()}">' for f in ["styles.css", "agent_transcript.css", "theme.css"])
brand = (ROOT / "src" / "assets" / "brand.svg").as_uri()
theme = json.loads(json.loads(pathlib.Path(DB).with_name("local-storage.json").read_text(encoding="utf-8"))["hub.theme"])
bg = db.execute("select image from backgrounds where id=?", (theme["id"].split(":", 1)[1],)).fetchone()[0]
page = f"""<!DOCTYPE html><html lang="zh-CN" data-bg-mode="figure" style="--veil:.0224;--panel-alpha:.1648;--panel-blur:1.68px;--fill-blur:11.68px;--btn:hsl(248 34% 64%);--btn-hover:hsl(248 34% 58%)"><head><meta charset="utf-8">{css}</head><body>
<div id="app"><div class="theme-backdrop" aria-hidden="true"><div class="bg-layer figure visible measured" style="--bg-img:url('{bg}');--bg-ar:700 / 1026"></div><div class="bg-layer"></div><div class="bg-veil"></div></div>
<div class="shell"><aside class="sidebar">
<div class="brand" id="window-drag-region"><img class="brand-mark" src="{brand}" alt=""><div><strong>同席</strong><span>AGENT HUB</span></div><button type="button" class="version" id="app-version">3.9.15</button><button id="new-conversation" class="icon-button filled">{icon('plus')}</button></div>
<label class="search">{icon('search')}<input id="search" placeholder="搜索会话或消息" maxlength="120"><kbd>Ctrl K</kbd></label>
<div class="filters"><button data-filter="all" class="selected">全部</button><button data-filter="direct">私聊</button><button data-filter="group">群聊</button></div>
<div class="list-label"><span id="list-label">最近会话</span><button id="archive-filter">{icon('archive')}<span>归档</span></button></div>
<div id="conversation-list" class="conversation-list">{''.join(items)}</div>
<div class="sidebar-bottom"><div class="sidebar-actions"><button id="service-link">{icon('settings')}<span>成员与服务</span><span class="count-pill" id="member-count">7</span></button><button id="theme-link" class="icon-button">{icon('palette')}</button></div></div>
</aside>
<main id="main" class="main"><header class="chat-header project-agent-room-header"><div class="chat-heading">{avatar(chat_agent)}<div><h1>{esc(chat_name)}</h1><p>{esc(project)} · 专属会话</p></div></div><div class="header-actions"><span id="project-agent-connection" class="connection-badge"><span class="status-dot"></span>已连接</span><button id="project-team-return" class="secondary">团队对话</button></div></header>
<section class="project-agent-room-body"><div class="project-agent-chat"><div class="project-agent-chat-heading"><span class="project-chat-settings-note">本项目会话 · 模型由项目成员配置统一管理</span><button type="button" class="text-button" data-open-cli>在 CLI 中打开</button><button type="button" class="text-button stop-reply"><span class="stop-glyph" aria-hidden="true"></span>停止</button></div>
<div class="project-agent-chat-messages" role="log"><div class="agent-transcript-list">{''.join(entries)}</div></div>
<form class="project-agent-chat-composer"><div class="composer-resizer"></div><textarea maxlength="16000" rows="2" placeholder="发消息给 {esc(chat_name)}…"></textarea><div class="project-chat-composer-bottom"><label class="attachment-picker"><span aria-hidden="true">＋</span></label><span></span><button type="submit" class="primary">发送{icon('arrow')}</button></div></form></div></section></main></div>
<div class="window-controls"><button id="hud-toggle">▣</button><button id="window-minimize">−</button><button id="window-maximize">□</button><button id="window-close">×</button></div>
</div></body></html>"""
(OUT / "ref.html").write_text(page, encoding="utf-8")

PROBE = r"""() => {
  const pick = (el) => { const s = getComputedStyle(el), r = el.getBoundingClientRect();
    const keys = ['font-size','font-weight','line-height','font-family','color','background-color','background-image','border-top','border-right','border-bottom','border-left','border-radius','padding','margin','box-shadow','backdrop-filter','gap','letter-spacing','text-transform','opacity','display','white-space'];
    const o = {rect:[+r.x.toFixed(1),+r.y.toFixed(1),+r.width.toFixed(1),+r.height.toFixed(1)]}; for (const k of keys) { const v = s.getPropertyValue(k); if (v && v!=='none' && v!=='normal' && v!=='0px' && v!=='rgba(0, 0, 0, 0)') o[k]=v; } return o; };
  const sels = ['.shell','.sidebar','.brand','.brand-mark','.brand strong','.brand span','.version','#new-conversation','#new-conversation svg','.search','.search svg','.search input','.search kbd',
   '.filters','.filters button.selected','.filters button:not(.selected)','.list-label','#list-label','#archive-filter','#archive-filter svg','.conversation-list',
   '.conversation-item:not(.conversation-branch) .conversation','.conversation-item:not(.conversation-branch) .avatar','.conversation-title','.conversation-preview','.conversation-meta','.conversation-meta span',
   '.conversation.active','.conversation.active::before','.conversation-branch','.conversation-branch-row','.group-avatar.paired','.group-avatar.paired .avatar:first-child','.group-avatar.paired .avatar:last-child','.project-expand','.project-expand svg','.project-subnav',
   '.project-module-row','.project-module-icon','.project-module-row .project-module-avatar','.project-module-row.active','.project-active-dot','.attachment-picker','.message-attachments','.attachment-file','.attachment-file img','.attachment-file span','.attachment-file small','.sidebar-bottom','.sidebar-actions','#service-link','#service-link svg','.count-pill','#theme-link',
   '.main','.chat-header','.chat-heading','.chat-heading .avatar','.chat-heading h1','.chat-heading p','.header-actions','#project-team-return','.window-controls','.window-controls button','#window-close',
   '.project-agent-room-body','.project-agent-chat','.project-agent-chat-heading','.project-chat-settings-note','[data-open-cli]','.stop-reply','.stop-glyph','.project-agent-chat-messages','.agent-transcript-list',
   '.agent-output-entry','.agent-output-entry .agent-turn-meta','.agent-output-entry .agent-turn-meta span','.agent-output-entry time','.agent-output-entry .agent-turn-text','.agent-output-entry .agent-turn-text p','.agent-turn-text code','.agent-turn-text pre','.agent-turn-text pre code','.agent-turn-text li','.agent-turn-text ul','.agent-turn-text ol','.agent-turn-text strong','.agent-turn-text h3',
   '.agent-turn-thought','.agent-turn-thought summary','.agent-chat-share','.agent-turn-actions',
   '.agent-user-entry.own','.agent-user-entry.own .agent-turn-meta','.agent-user-entry.own .agent-turn-text','.agent-user-entry:not(.own)','.agent-user-entry:not(.own) .agent-turn-text','[data-entry-live]',
   '.project-agent-chat-composer','.project-agent-chat-composer textarea','.project-chat-composer-bottom','.project-chat-composer-bottom .primary','.primary svg','.composer-resizer'];
  const out = {}; for (const sel of sels) { const pseudo = sel.match(/::(before|after)$/); const el = document.querySelector(pseudo ? sel.replace(/::.*/, '') : sel); if (!el) { out[sel] = null; continue; }
    if (pseudo) { const s = getComputedStyle(el, '::' + pseudo[1]); out[sel] = {content: s.content, width: s.width, height: s.height, left: s.left, top: s.top, background: s.backgroundColor, radius: s.borderRadius}; } else out[sel] = pick(el); }
  return out; }"""

from playwright.sync_api import sync_playwright
with sync_playwright() as p:
    b = p.chromium.launch()
    pg = b.new_page(viewport={"width": W, "height": H}, device_scale_factor=1.25)
    pg.goto((OUT / "ref.html").as_uri())
    pg.wait_for_timeout(800)
    pg.evaluate("() => { const m = document.querySelector('.project-agent-chat-messages'); const v = m.querySelector('.agent-transcript-viewport') || m; m.scrollTop = 1e9; v.scrollTop = 1e9; }")
    pg.screenshot(path=str(OUT / "ref.png"))
    (OUT / "ref.json").write_text(json.dumps(pg.evaluate(PROBE), ensure_ascii=False, indent=1), encoding="utf-8")
    b.close()
print("ok", OUT)
