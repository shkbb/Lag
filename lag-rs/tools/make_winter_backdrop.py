"""The picture behind the Winter theme, drawn from numbers only: a night sky with northern lights over mountains,
a spruce forest and snow.

    python -I tools/make_winter_backdrop.py [OUT.jpg]

Writes crates/lag-app/ui/theme/winter-backdrop.jpg (needs Pillow and numpy; always the same picture).
"""
import os
import sys
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

W, H = 2560, 1440
HERE = os.path.dirname(os.path.abspath(__file__))
OUT = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
    HERE, "..", "crates", "lag-app", "ui", "theme", "winter-backdrop.jpg")
rng = np.random.default_rng(24)


def rgb(text):
    return np.array([int(text[i:i + 2], 16) for i in (1, 3, 5)], float)


def noise(n, octaves, first=2, fall=0.5):
    """A smooth line of `n` values around 0, made of `octaves` ever finer waves."""
    out, size = np.zeros(n), 1.0
    for o in range(octaves):
        points = first * 2 ** o + 1
        knots = rng.uniform(-1, 1, points)
        t = np.linspace(0, points - 1.0001, n)
        i = t.astype(int)
        f = t - i
        f = f * f * (3 - 2 * f)
        out += size * (knots[i] * (1 - f) + knots[np.minimum(i + 1, points - 1)] * f)
        size *= fall
    return out


yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)

# the sky
stops = [(0.0, "#050B18"), (0.35, "#0B1E38"), (0.6, "#1B4467"), (0.78, "#4C86A8"), (1.0, "#8FBBD0")]
ys = np.arange(H) / (H * 0.80)
sky = np.stack([np.interp(ys, [s[0] for s in stops], [rgb(s[1])[c] for s in stops]) for c in range(3)], -1)
img = np.repeat(sky[:, None, :], W, 1).astype(np.float32)

# stars
stars = Image.new("L", (W, H))
draw = ImageDraw.Draw(stars)
for _ in range(900):
    x, y = rng.uniform(0, W), rng.uniform(0, 1) ** 1.6 * H * 0.6
    light = int(rng.uniform(40, 200) * (1 - y / (H * 0.7)))
    r = rng.choice([0.6, 0.8, 1.2, 1.7], p=[0.5, 0.3, 0.15, 0.05])
    draw.ellipse((x - r, y - r, x + r, y + r), fill=max(0, light))
img += np.asarray(stars.filter(ImageFilter.GaussianBlur(0.6)), np.float32)[..., None] * rgb("#DDEBFF") / 255

# northern lights: curtains, sharp below and fading upwards
for base, sway, tall, low, high, power in [(0.42, 0.10, 0.34, "#3FE0B8", "#4C7BFF", 0.50),
                                           (0.33, 0.12, 0.30, "#57D8E8", "#7A6BFF", 0.36),
                                           (0.50, 0.06, 0.22, "#6FF0D0", "#4FA0FF", 0.26)]:
    foot = (base + sway * noise(W, 3)) * H
    rays = np.clip(0.55 + 0.35 * noise(W, 5, 6) + 0.18 * noise(W, 3, 90), 0, 1.3)
    up = (foot[None, :] - yy) / (tall * H)
    glow = np.where(up > 0, np.exp(-2.6 * up) * (1 - np.exp(-30 * up)), 0) * rays[None, :]
    glow = Image.fromarray(np.clip(glow * 180, 0, 255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(9))
    glow = np.asarray(glow, np.float32) / 180
    mix = np.clip(up, 0, 1)[..., None]
    img += (glow * power)[..., None] * (rgb(low) * (1 - mix) + rgb(high) * mix)

# mountains: peaks with ridges that run down from them; one side of a ridge takes the light, the other is in shade
def peaks(count, sharp):
    """A line of summits 0..1 with straight, broken slopes."""
    out = np.zeros(W)
    at = np.linspace(-0.05, 1.05, count) + rng.uniform(-0.45, 0.45, count) / count
    for x, tall in zip(at * W, rng.uniform(0.45, 1.0, count)):
        wide = W / count * rng.uniform(1.0, 1.7)
        out = np.maximum(out, tall * np.clip(1 - np.abs(np.arange(W) - x) / wide, 0, 1) ** sharp)
    return out


for level, tall, count, rock, snow, haze in [(0.80, 0.27, 7, "#2F5B7A", "#B9DBEA", 0.50),
                                             (0.86, 0.19, 9, "#173852", "#93BDD3", 0.28)]:
    rough = noise(W, 7, 18, 0.55)
    top = (level - tall * np.clip(0.15 + 0.85 * peaks(count, 1.25) + 0.05 * rough, 0, 1.1)) * H
    deep = yy - top[None, :]
    mask = np.clip(deep, 0, 1)
    down = np.clip(deep / (tall * H), 0, 1)
    # ridges: a height over the face of the mountain, lit from the left
    face = np.zeros((H, W), np.float32)
    for step, size, lean in [(150, 1.0, 0.55), (70, 0.6, -0.45), (34, 0.22, 0.3)]:
        knots = rng.uniform(-1, 1, (H // step + 3, W // step + 3)).astype(np.float32)
        small = Image.fromarray(np.clip(knots * 127 + 128, 0, 255).astype(np.uint8))
        big = np.asarray(small.resize((W + 2 * step, H + 2 * step), Image.Resampling.BICUBIC), np.float32) / 127 - 1
        moved = big[(yy + step * 0.5).astype(int), ((xx + deep * lean) % W).astype(int)]
        face += size * (1 - 2 * np.abs(moved))
    light = np.gradient(face, axis=1) * 26 + np.gradient(top)[None, :] * -0.22
    light = Image.fromarray((np.clip(0.5 + light * 0.8, 0, 1) * 255).astype(np.uint8))
    light = np.asarray(light.filter(ImageFilter.GaussianBlur(2.2)), np.float32) / 255
    cover = np.clip(1.25 - down * 1.35 + 0.22 * face, 0, 1)
    shade = rgb(rock) * 0.8 + rgb(snow) * 0.2
    white = shade + (rgb(snow) - shade) * light[..., None]
    stone = rgb(rock) * (0.72 + 0.5 * light[..., None])
    color = stone + (white - stone) * cover[..., None]
    fog = np.clip(down * 1.25, 0, 1)[..., None]
    color = color + (rgb("#7FAEC6") - color) * (haze * fog + haze * 0.30)
    img = img * (1 - mask[..., None]) + color * mask[..., None]

img = Image.fromarray(np.clip(img, 0, 255).astype(np.uint8))


def spruce(draw, x, y, tall, ink, snow):
    """A spruce standing at (x, y): ragged branches, snow lying on some of them."""
    tiers = int(np.clip(tall / 26, 7, 15))
    wide = tall * rng.uniform(0.17, 0.23)
    up = tall * 1.55 / tiers
    draw.rectangle((x - tall * 0.011, y - tall * 0.1, x + tall * 0.011, y), fill=ink)
    draw.polygon([(x - tall * 0.012, y - tall * 0.8), (x, y - tall), (x + tall * 0.012, y - tall * 0.8)], fill=ink)
    for i in range(tiers, 0, -1):
        t = i / tiers
        at, half = y - tall * (0.99 - t * 0.92), wide * t ** 0.9
        for side in (-1, 1):
            reach = half * rng.uniform(0.72, 1.12)
            hang = up * rng.uniform(0.10, 0.34)
            low = [(x + side * reach * f, at + hang * f - up * rng.uniform(0.02, 0.16) * (k % 2))
                   for k, f in enumerate((1.0, 0.8, 0.62, 0.45, 0.25, 0.0))]
            draw.polygon([(x, at - up * 0.95), (x + side * reach * 0.5, at - up * 0.22)] + low, fill=ink)
            if snow and rng.uniform() < 0.8:
                a, b = sorted(rng.uniform(0.12, 1.0, 2))
                b = max(b, a + 0.3)
                lie = lambda f: at - up * 0.95 + (up * 0.95 + hang) * min(1.0, f) ** 0.62
                edge = [(x + side * reach * f, lie(f)) for f in np.linspace(a, min(b, 1.0), 5)]
                deep = up * rng.uniform(0.10, 0.2)
                under = [(px - side * reach * 0.03, py + deep * np.sin(np.pi * k / 4)) for k, (px, py) in enumerate(edge)]
                draw.polygon(edge + under[::-1], fill=snow)


def forest(level, wave, count, tall, ink, snow, blur, ground):
    global img
    scale = 2
    layer = Image.new("RGBA", (W * scale, H * scale))
    draw = ImageDraw.Draw(layer)
    line = (level + wave * noise(W, 3)) * H
    for x in np.sort(rng.uniform(-40, W + 40, count)):
        i = int(np.clip(x, 0, W - 1))
        spruce(draw, x * scale, (line[i] + 6) * scale, rng.uniform(*tall) * scale, ink, snow)
    if ground:
        points = [(i * scale, line[i] * scale) for i in range(0, W, 8)]
        draw.polygon(points + [(W * scale, line[-1] * scale), (W * scale, H * scale), (0, H * scale)], fill=ground)
    layer = layer.resize((W, H), Image.Resampling.LANCZOS)
    if blur:
        layer = layer.filter(ImageFilter.GaussianBlur(blur))
    img = Image.alpha_composite(img.convert("RGBA"), layer).convert("RGB")


def mist(level, thick, power):
    global img
    a = np.asarray(img, np.float32)
    veil = np.exp(-(((yy / H - level) / thick) ** 2)) * power * (0.75 + 0.25 * noise(W, 4, 3)[None, :])
    img = Image.fromarray(np.clip(a + (rgb("#9CC6DA") - a) * veil[..., None], 0, 255).astype(np.uint8))


forest(0.835, 0.012, 420, (40, 80), "#2B566F", None, 0.8, "#4F829C")
mist(0.84, 0.035, 0.5)
forest(0.885, 0.014, 210, (80, 160), "#173A50", "#5E8FA9", 0.4, "#5F93AE")
mist(0.90, 0.03, 0.32)
forest(0.95, 0.018, 58, (150, 350), "#081B2A", "#8FB9CE", 0, "#89B6CC")

# light on the snow in front, darker towards the edge of the picture
a = np.asarray(img, np.float32)
edge = np.clip((yy / H - 0.95) / 0.05, 0, 1)[..., None]
a = a * (1 - 0.42 * edge)
# snow in the air
flakes = np.zeros((H, W), np.float32)
for count, r, blur, light in [(900, (0.8, 1.6), 0.7, 150), (180, (2, 3.6), 1.8, 120), (34, (5, 10), 5, 80)]:
    layer = Image.new("L", (W, H))
    draw = ImageDraw.Draw(layer)
    for x, y, s in zip(rng.uniform(0, W, count), rng.uniform(0, H, count), rng.uniform(*r, count)):
        draw.ellipse((x - s, y - s, x + s, y + s), fill=light)
    flakes += np.asarray(layer.filter(ImageFilter.GaussianBlur(blur)), np.float32)
a = a + flakes[..., None] * rgb("#EAF5FF") / 255
# a grain finer than the eye sees: no bands in the sky
a += rng.normal(0, 1.1, (H, W, 1))
Image.fromarray(np.clip(a, 0, 255).astype(np.uint8)).save(OUT, quality=86, optimize=True, progressive=False)
print("wrote", os.path.normpath(OUT), os.path.getsize(OUT) // 1024, "KB")
