"""Compare .trac with Opus. Usage: compare.py WORKDIR tune|unseen|fresh [--rates 48,64,96] [--saving 0.1] [--set NAME=VALUE]...

Opus is encoded at the asked bitrate; its real bitrate is measured from the packets. Every clip is
then encoded as .trac with `saving` less than that clip's real Opus bitrate, whole file counted.
"""
import argparse, glob, json, os, re, subprocess, tempfile

os.environ["NUMBA_NUM_THREADS"] = os.environ["OMP_NUM_THREADS"] = "1"
from concurrent.futures import ProcessPoolExecutor

import numpy as np
import soundfile as sf

TRAC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../target/release/trac")
WORK = ""


def packets(path):
    """Bytes of audio packets in an Ogg file, without the two header packets."""
    d, p, sizes, cur = open(path, "rb").read(), 0, [], 0
    while p < len(d):
        n = d[p + 26]
        lacing = d[p + 27 : p + 27 + n]
        for l in lacing:
            cur += l
            if l < 255:
                sizes.append(cur)
                cur = 0
        p += 27 + n + sum(lacing)
    return sum(sizes[2:])


def peaq(ref, test):
    g = f"{WORK}/tools/peaq/src/"
    o = subprocess.run([g + "peaq", f"--gst-plugin-load={g}.libs/libgstpeaq.so", ref, test], capture_output=True, text=True).stdout
    get = lambda k: float(re.search(k + r"\s*[:=]\s*(-?[\d.]+)", o)[1])
    mod, adb = get("AvgModDiff1B"), get("ADBB")
    # 2f-model, limited to 0..100
    f2 = 56.1345 / (1 + (-0.0282 * mod - 0.8628) ** 2) - 27.1451 * adb + 86.3515
    return {"f2": max(0.0, min(100.0, f2)), "peaq": get("Objective Difference Grade")}


_tools = {}


def score(ref, test):
    import zimtohrli
    from visqol.api import VisqolApi

    if not _tools:
        _tools["z"] = zimtohrli.Pyohrli()
        v = VisqolApi()
        v.create(mode="audio")
        _tools["v"] = v
    a, _ = sf.read(ref, always_2d=True)
    b, _ = sf.read(test, always_2d=True)
    d = np.sqrt(np.mean([_tools["z"].distance(a[:, c], b[:, c]) ** 2 for c in range(a.shape[1])]))
    return {**peaq(ref, test), "zimt": float(zimtohrli.mos_from_zimtohrli(float(d))), "visqol": float(_tools["v"].measure(ref, test).moslqo)}


def job(a):
    global WORK
    WORK, clip, rate, saving, extra = a
    ref = f"{WORK}/ref/{clip}.wav"
    n, fs = sf.info(ref).frames, 48000
    with tempfile.TemporaryDirectory() as t:
        env = dict(os.environ, LD_LIBRARY_PATH=f"{WORK}/tools/opus/lib")
        subprocess.run(["opusenc", "--quiet", "--bitrate", str(rate), ref, f"{t}/a.opus"], check=True, env=env, capture_output=True)
        subprocess.run(["opusdec", "--quiet", "--rate", "48000", "--no-dither", f"{t}/a.opus", f"{t}/a.wav"], check=True, env=env, capture_output=True)
        x, _ = sf.read(f"{t}/a.wav", always_2d=True)
        x = np.vstack([x[:n], np.zeros((max(0, n - len(x)), x.shape[1]))])
        sf.write(f"{t}/a.wav", x, fs, "PCM_16")
        kbps = packets(f"{t}/a.opus") * 8 * fs / n / 1000
        opus = {"kbps": kbps, **score(ref, f"{t}/a.wav")}
        subprocess.run([TRAC, "encode", ref, f"{t}/b.trac", "--bitrate", str(kbps * (1 - saving)), *extra], check=True)
        subprocess.run([TRAC, "decode", f"{t}/b.trac", f"{t}/b.wav"], check=True)
        trac = {"kbps": os.path.getsize(f"{t}/b.trac") * 8 * fs / n / 1000, **score(ref, f"{t}/b.wav")}
    return {"clip": clip, "rate": rate, "opus": opus, "trac": trac}


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("work")
    p.add_argument("group", choices=["tune", "unseen", "fresh"])
    p.add_argument("--rates", default="48,64,96")
    p.add_argument("--saving", type=float, default=0.1)
    p.add_argument("--set", action="append", default=[])
    p.add_argument("--json")
    a = p.parse_args()
    clips = sorted(os.path.basename(f)[:-4] for f in glob.glob(f"{a.work}/ref/{a.group}_*.wav"))
    extra = [x for s in a.set for x in ("--set", s)]
    jobs = [(os.path.abspath(a.work), c, int(r), a.saving, extra) for r in a.rates.split(",") for c in clips]
    with ProcessPoolExecutor(4) as pool:
        rows = list(pool.map(job, jobs))
    if a.json:
        json.dump(rows, open(a.json, "w"), indent=1)
    print(f"{a.group}: {len(clips)} clips. Averages, Opus -> .trac, difference with 95% range, clips where .trac is at least as good")
    for r in sorted({x["rate"] for x in rows}):
        v = [x for x in rows if x["rate"] == r]
        print(f"Opus at {r}:")
        for k in v[0]["opus"]:
            o, t = (np.array([x[c][k] for x in v]) for c in ("opus", "trac"))
            d = t - o
            print(f"  {k:7}{o.mean():8.3f} -> {t.mean():8.3f}  {d.mean():+.3f} ±{1.96 * d.std(ddof=1) / len(d) ** 0.5:.3f}", "" if k == "kbps" else f" {(d >= 0).sum()}/{len(d)}")
