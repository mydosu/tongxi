"""从 src/assets/brand.svg、brand-small.svg 生成全部图标：桌面 ico/png、手机壳各尺寸、安卓自适应前景。

桌面是透明底；手机图标必须有底板，用近白到冰蓝的渐变垫一层。已有的手机 png 按原尺寸原地重画，不新增文件。
用法（换图标后重跑）：python scripts/build_icon.py
"""
from io import BytesIO
from pathlib import Path
import re
import struct

from PIL import Image
from playwright.sync_api import sync_playwright

root = Path(__file__).resolve().parents[1]
assets = root / 'src' / 'assets'
desktop = root / 'desktop-gpui' / 'icons'
mobile = root / 'mobile'
res = mobile / 'src-tauri' / 'gen' / 'android' / 'app' / 'src' / 'main' / 'res'
inner = {
    name: re.search(r'<svg[^>]*>(.*)</svg>', (assets / f'{name}.svg').read_text(encoding='utf-8'), re.S)[1]
    for name in ('brand', 'brand-small')
}
PLATE = ('<linearGradient id="plate" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#fff"/>'
         '<stop offset=".6" stop-color="#fbfaff"/><stop offset="1" stop-color="#eaf2fc"/></linearGradient>')


def art(size: int, fill: float = 1, plate: str = '') -> str:
    """fill：图形占画布的比例；plate：底板形状（空 = 透明底）。小尺寸换加粗版。"""
    body = inner['brand-small' if size * fill <= 32 else 'brand']
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="{size}" height="{size}">'
            f'<defs>{PLATE}</defs>{plate}<g transform="translate(128 128) scale({fill}) translate(-128 -128)">{body}</g></svg>')


SQUARE = '<rect width="256" height="256" fill="url(#plate)"/>'
ROUNDED = '<rect x="8" y="8" width="240" height="240" rx="60" fill="url(#plate)"/>'
CIRCLE = '<circle cx="128" cy="128" r="122" fill="url(#plate)"/>'

with sync_playwright() as playwright:
    browser = playwright.chromium.launch(headless=True)

    def render(size: int, **kw) -> bytes:
        # 各尺寸独立栅格化，保留小图的抗锯齿细节。
        page = browser.new_page(viewport={'width': size, 'height': size}, device_scale_factor=1)
        page.set_content('<style>html,body{margin:0;overflow:hidden}svg{display:block}</style>' + art(size, **kw))
        png = page.screenshot(omit_background=True)
        page.close()
        return png

    sizes = (16, 24, 32, 48, 64, 128, 256)
    pngs = {size: render(size) for size in sizes}
    (desktop / 'icon.png').write_bytes(pngs[256])
    (desktop / 'tray.png').write_bytes(pngs[32])

    plated = [*(mobile / 'src-tauri' / 'icons').rglob('*.png'), mobile / 'public' / 'icon.png', *res.glob('mipmap-*/*.png')]
    for path in plated:
        size = Image.open(path).width
        if path.name == 'ic_launcher_foreground.png':
            # 自适应前景：108dp 画布只有中间 66dp 保证露出来，底板由 ic_launcher_background.xml 补。
            png = render(size, fill=0.54)
        elif 'round' in path.name:
            png = render(size, fill=0.66, plate=CIRCLE)
        elif path.parent.name == 'ios':
            png = render(size, fill=0.7, plate=SQUARE)
        else:
            png = render(size, fill=0.7, plate=ROUNDED)
        path.write_bytes(png)
    big = Image.open(BytesIO(render(1024, fill=0.7, plate=ROUNDED)))
    mobile_ico = [render(size, fill=0.7, plate=ROUNDED) for size in sizes]
    browser.close()

big.save(mobile / 'src-tauri' / 'icons' / 'icon.icns')


def write_ico(path: Path, images: list[bytes]) -> None:
    entries, offset = [], 6 + 16 * len(sizes)
    for size, png in zip(sizes, images):
        # ICO 用零表示 256 像素，PNG 原样嵌入以保留透明度。
        entries.append(struct.pack('<BBBBHHII', size % 256, size % 256, 0, 0, 1, 32, len(png), offset))
        offset += len(png)
    path.write_bytes(struct.pack('<HHH', 0, 1, len(sizes)) + b''.join(entries) + b''.join(images))
    # 读回文件，确认目录和 PNG 偏移写对了。
    saved = path.read_bytes()
    for index in range(len(sizes)):
        at = struct.unpack_from('<BBBBHHII', saved, 6 + 16 * index)[7]
        assert saved[at:at + 8] == b'\x89PNG\r\n\x1a\n'


write_ico(desktop / 'icon.ico', list(pngs.values()))
write_ico(mobile / 'src-tauri' / 'icons' / 'icon.ico', mobile_ico)

# 自检：安卓前景四角透明、居中、落在安全区里。
for path in res.glob('mipmap-*/ic_launcher_foreground.png'):
    image = Image.open(path).convert('RGBA')
    box, size = image.getchannel('A').getbbox(), image.width
    assert image.getpixel((0, 0))[3] == 0 and box, path
    assert (box[2] - box[0]) / size <= 66 / 108, f'{path}: 超出安全区'
    assert all(abs((box[i] + box[i + 2]) / 2 - size / 2) <= size * 0.03 for i in (0, 1)), f'{path}: 没居中'
print(f'桌面 {len(sizes)} 个尺寸，手机 {len(plated)} 张')
