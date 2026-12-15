"""Run python site/build.py to rebuild the localized GitHub Pages HTML."""
from html import escape
from pathlib import Path
import re

root = Path(__file__).resolve().parents[1]
docs = root / 'docs'
base = 'https://shkbb.github.io/Lag/'
repo = 'https://github.com/shkbb/Lag'
download = repo + '/releases/latest/download/Lag-win-'
source = (root / 'lag-rs/crates/lag-core/src/i18n.rs').read_text(encoding='utf8')
languages = dict(re.findall(r'\("([a-z]{2})", "([^"]+)", "[A-Z]{2}"\)', source.split('languages! {')[1].split('}')[0]))
blocks = (root / 'site/translations.txt').read_text(encoding='utf8').strip().split('\n\n')
assert [block.split('|')[0] for block in blocks] == list(languages), 'Match the app language list and order'
links = '\n'.join(f'<link rel="alternate" hreflang="{code}" href="{base}{code}.html">' for code in languages)
hotkey = '<span class="hotkey"><kbd>Alt</kbd> + <kbd>F10</kbd></span>'

# Only the neutral entry point negotiates. Explicit language URLs are shareable.
detect = """<script>
(() => {
  const supported = 'LANGUAGES'.split(' ');
  let chosen;
  try { chosen = localStorage.getItem('lag.language'); } catch {}
  if (!supported.includes(chosen)) {
    for (const tag of navigator.languages || [navigator.language]) {
      const code = tag.toLowerCase().split(/[-_]/)[0];
      const language = ['nb','nn'].includes(code) ? 'no' : code;
      if (supported.includes(language)) { chosen = language; break; }
    }
  }
  if (supported.includes(chosen) && chosen !== 'en') {
    location.replace(chosen + '.html' + location.search + location.hash);
  }
})();
</script>""".replace('LANGUAGES', ' '.join(languages))

singular = {
    'uk': ('Збережи останню', 'хвилину'), 'be': ('Захавай апошнюю', 'хвіліну'),
    'de': ('Sichere die letzte', 'Minute'), 'fr': ('Garde la dernière', 'minute'),
    'lt': ('Išsaugok paskutinę', 'minutę'), 'et': ('Salvesta viimane', 'minut'),
    'lv': ('Saglabā pēdējo', 'minūti'), 'fi': ('Tallenna viimeinen', 'minuutti'),
    'sv': ('Spara den senaste', 'minuten'), 'no': ('Lagre det siste', 'minuttet'),
    'da': ('Gem det sidste', 'minut'), 'it': ('Salva l’ultimo', 'minuto'),
    'es': ('Guarda el último', 'minuto'), 'pt': ('Guarde o último', 'minuto'),
}

def feature(line, media):
    heading, first, second, alt = line
    reverse = ' reverse' if media == 'audio' else ''
    return f'''<section class="wrap feature{reverse}">
<div><h2>{heading}</h2>
<p>{first}</p>
<p>{second}</p></div>
<figure><picture>
<source media="(prefers-reduced-motion: reduce)" srcset="media/{media}.webp">
<img src="media/{media}.gif" width="840" height="620" loading="lazy" alt="{alt}">
</picture></figure></section>'''

for block in blocks:
    lines = [escape(line).split('|') for line in block.splitlines()]
    (code, label, auto, record, faq, title, prefix, seconds, minute, minutes, sec, mins, length) = lines[0]
    desc, intro, cta, free, portable = lines[1]
    library, themes, dark, light = lines[2]
    releases, issues, privacy = lines[10]
    assert intro.count('@') == 1 and '#' in minutes and len(lines) == 11
    choices = '\n'.join(f'<a href="{key}.html" lang="{key}" hreflang="{key}" data-lang="{key}"'
                        + (' aria-current="page"' if key == code else '') + f'>{name}</a>'
                        for key, name in languages.items())
    buttons = []
    for i, n in enumerate([30, 1, 2, 5, 10, 15]):
        lead, duration = prefix, minutes.replace('#', str(n))
        if i == 0:
            duration = seconds
        elif i == 1:
            lead, duration = singular.get(code, (prefix, minute))
        elif i == 2:
            duration = {'uk':'2 хвилини', 'be':'2 хвіліны', 'lt':'2 minutes'}.get(code, duration)
        end = '間を保存。' if code == 'ja' else '.'
        if i == 2:
            initial = duration + end
        buttons.append(f'<button data-index="{i}" data-lead="{lead}" data-time="{duration}{end}" '
                       f'aria-pressed="{str(i == 2).lower()}" aria-label="{duration}">{n}{sec if i == 0 else mins}</button>')
    questions = '\n'.join(f'<details><summary>{q}</summary><p>{a}</p></details>' for q, a in lines[6:10])
    page = f'''<!doctype html>
<html lang="{code}">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Lag — {title}</title>
<meta name="description" content="{desc}">
<link rel="canonical" href="{base}{code}.html">
<link rel="alternate" hreflang="x-default" href="{base}">
{links}
<meta property="og:image" content="{base}media/social.jpg">
<meta property="og:title" content="Lag — {title}">
<meta property="og:description" content="{desc}">
<link rel="icon" href="media/lag.png">
<link rel="stylesheet" href="style.css?v=17">
<script defer src="app.js?v=17"></script>
<header><div class="wrap bar">
<a class="brand" href="{code}.html"><img src="media/lag.png" alt="" width="36" height="36">Lag</a>
<nav><a href="#record">{record}</a><a href="#faq">{faq}</a><a href="{repo}">GitHub ↗</a>
<details class="languages">
<summary aria-label="{label} · {languages[code]}">
<svg aria-hidden="true" viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.6"><circle cx="12" cy="12" r="10"/><ellipse cx="12" cy="12" rx="4.5" ry="10"/><path d="M2 12h20"/></svg>
<span>{languages[code]}</span><b>{code.upper()}</b></summary>
<div><a href="./" data-lang="">{auto}</a>
{choices}</div></details></nav>
</div></header>
<main>
<section class="wrap hero">
<div class="intro">
<div class="eyebrow">{title}</div>
<h1 aria-live="polite"><span>{prefix}</span><br><em id="time">{initial}</em></h1>
<p>{intro.replace('@',hotkey)}</p>
<div class="timeline" role="group" aria-label="{length}">
<div class="ruler"></div>
{chr(10).join(buttons)}
</div>
<a class="download" href="{download}Setup.exe"><span aria-hidden="true">↓</span>{cta}</a>
<div class="sub">{free} · Windows 10 / 11 x64<a href="{download}Portable.zip">{portable}</a></div>
</div>
<div class="viewer">
<a href="media/dark.webp" id="zoom"><img id="library" width="1050" height="710" fetchpriority="high" src="media/dark.webp" alt="{library}"></a>
<div class="switch" role="group" aria-label="{themes}">
<button aria-pressed="true" data-theme="dark">{dark}</button><button aria-pressed="false" data-theme="light">{light}</button><button aria-pressed="false" data-theme="neon">GTA VI</button>
</div></div></section>
<div class="pad" id="record">
{feature(lines[3],'presets')}
{feature(lines[4],'audio')}
</div>
<section class="wrap qa" id="faq"><h2>{lines[5][0]}</h2><div>
{questions}
</div></section></main>
<footer><div class="wrap bar"><b>Lag</b><nav><a href="{repo}/releases">{releases}</a><a href="{repo}/issues">{issues}</a><a href="{repo}/blob/main/PRIVACY.md">{privacy}</a><a href="{repo}/blob/main/LICENSE">GPL v3</a></nav></div></footer>
</html>
'''
    (docs / f'{code}.html').write_text(page, encoding='utf8', newline='\n')
    if code == 'en':
        (docs / 'index.html').write_text(page.replace('<title>', detect + '\n<title>'), encoding='utf8', newline='\n')
