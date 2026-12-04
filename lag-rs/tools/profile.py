"""Names and counts a profile taken by `Lag.exe --gpu-check` (bench-scroll writes <out-dir>/profile.txt).

    python tools/profile.py <out-dir>/profile.txt [target/release/Lag.exe]

Each line of profile.txt is one sample of the UI thread (every ~1 ms while scrolling), frames leaf first as
`module+0xoffset`. Lag.exe offsets are named with MinGW's addr2line (the gnu toolchain keeps DWARF line tables).
Prints where the time goes: by area (interpreter, Slint core, renderer, GPU driver, Lag, idle), the functions with
the most samples of their own, and the functions most often on the stack.
"""
import collections, os, re, subprocess, sys

ADDR2LINE = os.environ.get("ADDR2LINE") or (
    r"C:\Users\dound\AppData\Local\Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe\mingw64\bin\addr2line.exe"
)
BASE = 0x140000000


def main():
    prof = sys.argv[1]
    exe = sys.argv[2] if len(sys.argv) > 2 else os.path.join(os.path.dirname(__file__), "..", "target", "release", "Lag.exe")
    samples = [l.strip().split(";") for l in open(prof, encoding="utf-8") if l.strip()]
    offs = sorted({int(f.split("+")[1], 16) for s in samples for f in s if f.startswith("Lag.exe+")})
    names = {}
    if offs:
        inp = "\n".join(hex(BASE + o) for o in offs) + "\n"
        out = subprocess.run([ADDR2LINE, "-a", "-f", "-C", "-i", "-e", exe], input=inp, capture_output=True, text=True, errors="replace").stdout
        cur = None
        for line in out.splitlines():
            if re.fullmatch(r"0x[0-9a-f]+", line.strip()):
                cur = int(line.strip(), 16) - BASE
                names[cur] = []
            elif cur is not None:
                names[cur].append(line.strip())
        # pairs (function, file:line), innermost first
        for k, v in names.items():
            names[k] = [(v[i], v[i + 1] if i + 1 < len(v) else "") for i in range(0, len(v), 2)]

    def frames(f):
        """(function, file) pairs for one frame, innermost first."""
        mod, off = f.split("+")
        if mod == "Lag.exe":
            return names.get(int(off, 16)) or [("?", "")]
        return [(mod, mod)]

    def area(fn, file):
        f = file.replace("\\", "/").lower()
        if "slint-interpreter" in f:
            return "interpreter"
        if "i-slint-renderer-femtovg" in f:
            return "renderer (slint femtovg)"
        if "femtovg" in f:
            return "femtovg"
        if "i-slint-core" in f:
            if "item_rendering" in f or "items" in f:
                return "slint core: items / rendering"
            if "layout" in f:
                return "slint core: layout"
            if "properties" in f:
                return "slint core: properties"
            if "textlayout" in f or "text" in f:
                return "slint core: text"
            return "slint core: other"
        if "i-slint-backend-winit" in f or "winit" in f:
            return "winit"
        if "lag-rs/crates" in f:
            return "lag"
        if f.endswith(".dll"):
            if "nvogl" in f:
                return "GPU driver (nvoglv64)"
            return "system dll: " + f.split("/")[-1]
        if "/rustc/" in f:
            return "rust std"
        return "other"

    total = len(samples)
    selfc, incl, areas = collections.Counter(), collections.Counter(), collections.Counter()
    idle = 0
    for s in samples:
        leaf = frames(s[0])[0]
        # the event loop waiting for messages: winit's GetMessage / MsgWaitForMultipleObjects with nothing of ours above
        flat = [p for f in s for p in frames(f)]
        top_lag = [p for p in flat if p[1].endswith(".dll") is False and "/rustc/" not in p[1].replace("\\", "/")]
        a = area(*leaf)
        # attribute a system/rust-std leaf to the first frame of a known area above it
        if a.startswith("system dll") or a in ("rust std", "other"):
            for p in flat[1:]:
                b = area(*p)
                if not (b.startswith("system dll") or b in ("rust std", "other")):
                    a = (a + " <- " + b) if a.startswith("system dll") else b
                    break
        if all(area(*p).startswith("system dll") or area(*p) in ("winit",) for p in flat[:12]) and any("winit" in p[1] for p in flat):
            idle += 1
        areas[a] += 1
        selfc[leaf[0][:150]] += 1
        for fn in {p[0][:150] for p in flat}:
            incl[fn] += 1

    print(f"{total} samples (~{total} ms of the UI thread)")
    print(f"\n== by area (leaf, system calls given to the area that made them)")
    for a, n in areas.most_common(18):
        print(f"{100*n/total:5.1f}%  {a}")
    print(f"\n== own time (leaf function)")
    for fn, n in selfc.most_common(25):
        print(f"{100*n/total:5.1f}%  {fn}")
    print(f"\n== on the stack (inclusive)")
    skip = ("main", "__tmainCRTStartup", "mainCRTStartup", "std::rt", "core::ops::function", "lang_start")
    shown = 0
    for fn, n in incl.most_common(400):
        if any(fn.startswith(k) for k in skip) or fn in ("?",):
            continue
        print(f"{100*n/total:5.1f}%  {fn}")
        shown += 1
        if shown >= 45:
            break


if __name__ == "__main__":
    main()
