"""左右拼对照图：左正式版截图，右 GPUI 小样截图，顶部各写一行说明。"""
import sys
from PIL import Image, ImageDraw, ImageFont
left, right, out = sys.argv[1:4]
a, b = Image.open(left).convert("RGB"), Image.open(right).convert("RGB")
h = max(a.height, b.height)
bar, gap = 44, 16
canvas = Image.new("RGB", (a.width + b.width + gap, h + bar), (243, 242, 250))
canvas.paste(a, (0, bar)); canvas.paste(b, (a.width + gap, bar))
draw = ImageDraw.Draw(canvas)
font = ImageFont.truetype(r"C:\Windows\Fonts\msyh.ttc", 20)
draw.text((12, 10), "正式版 v3.9.15（用户截图，网页 WebView2）", fill=(57, 64, 87), font=font)
draw.text((a.width + gap + 12, 10), "GPUI 小样（同一份库副本、同一主题）", fill=(57, 64, 87), font=font)
canvas.save(out)
print("ok", canvas.size)
