"""Fetch and prepare the test clips. Usage: clips.py WORKDIR

The split between tuning and unseen clips is fixed here and must not change: nothing about the
encoder or the format may be chosen by looking at results on the unseen clips. There are two unseen
sets: "unseen" was used for the first listening test, whose remarks led to changes, so "fresh" holds
other songs for judging what came after.

Clips are named by number only. MUSDB18-HQ is for non-commercial use, ODAQ has mixed Creative
Commons licences; no audio from either may be added to the repository.
"""
import os, re, struct, subprocess, sys, time, urllib.request, zlib
from concurrent.futures import ThreadPoolExecutor

MUSDB = "https://zenodo.org/records/3338373/files/musdb18hq.zip?download=1"
ODAQ = "https://zenodo.org/records/10405774/files/ODAQ.zip?download=1"
# Positions in the sorted list of ODAQ's unprocessed files (music and single instruments, no speech).
ODAQ_TUNE = [3, 5, 6, 8, 10, 11, 21]
ODAQ_UNSEEN = [0, 1, 2, 4, 7, 9, 22]
SONGS_TUNE, SONGS_UNSEEN = 28, 22  # evenly spread over MUSDB's train and test songs
SONGS_FRESH = 16  # from the test songs that "unseen" leaves out


def fetch(url, a, b):
    for wait in (3, 7, 15, 30, 0):
        try:
            r = urllib.request.Request(url, headers={"Range": f"bytes={a}-{b}"})
            d = urllib.request.urlopen(r, timeout=90).read()
            if len(d) == b - a + 1:
                return d
        except OSError:
            pass
        time.sleep(wait)
    raise RuntimeError(f"cannot read {url}")


def listing(url):
    """Files in a remote zip: name -> (method, packed size, size, offset)."""
    r = urllib.request.urlopen(urllib.request.Request(url, headers={"Range": "bytes=0-9"}))
    size = int(r.headers["Content-Range"].split("/")[1])
    base = size - 3000000
    tail = fetch(url, base, size - 1)
    e = tail.rfind(b"PK\6\6")
    if e >= 0:
        n, length, start = struct.unpack("<QQQ", tail[e + 32 : e + 56])
    else:
        e = tail.rfind(b"PK\5\6")
        n, length, start = struct.unpack("<HII", tail[e + 10 : e + 20])
    d = tail[start - base :] if start >= base else fetch(url, start, start + length - 1)
    out, p = {}, 0
    for _ in range(n):
        method, = struct.unpack("<H", d[p + 10 : p + 12])
        packed, full, nl, xl, cl = struct.unpack("<IIHHH", d[p + 20 : p + 34])
        offset, = struct.unpack("<I", d[p + 42 : p + 46])
        name = d[p + 46 : p + 46 + nl].decode("utf8", "replace")
        x, q = d[p + 46 + nl : p + 46 + nl + xl], 0
        while q < len(x):
            tag, l = struct.unpack("<HH", x[q : q + 4])
            if tag == 1:
                v = iter(struct.unpack(f"<{l // 8}Q", x[q + 4 : q + 4 + l // 8 * 8]))
                full = next(v) if full == 0xFFFFFFFF else full
                packed = next(v) if packed == 0xFFFFFFFF else packed
                offset = next(v) if offset == 0xFFFFFFFF else offset
            q += 4 + l
        out[name] = (method, packed, full, offset)
        p += 46 + nl + xl + cl
    return out


def unpack(url, entry, limit):
    """The first `limit` bytes of a file in a remote zip."""
    method, packed, _, offset = entry
    h = fetch(url, offset, offset + 29)
    s = offset + 30 + sum(struct.unpack("<HH", h[26:30]))
    d = fetch(url, s, s + min(packed, limit + 100000) - 1)
    return zlib.decompressobj(-15).decompress(d) if method == 8 else d


def main():
    work = sys.argv[1]
    raw, ref = f"{work}/raw", f"{work}/ref"
    os.makedirs(raw, exist_ok=True)
    os.makedirs(ref, exist_ok=True)
    jobs = []
    z = listing(ODAQ)
    names = sorted((n for n in z if "unprocessed/" in n and n.endswith(".wav")), key=lambda n: n.split("/")[-1])
    for group, picks in (("tune", ODAQ_TUNE), ("unseen", ODAQ_UNSEEN)):
        jobs += [(f"{group}_o{i}", ODAQ, z[names[k]], None) for i, k in enumerate(picks)]
    z = listing(MUSDB)
    for group, folder, count in (("tune", "train/", SONGS_TUNE), ("unseen", "test/", SONGS_UNSEEN)):
        songs = sorted(n for n in z if n.startswith(folder) and n.endswith("mixture.wav"))
        jobs += [(f"{group}_m{i:02d}", MUSDB, z[songs[i * len(songs) // count]], 60) for i in range(count)]
    left = [n for i, n in enumerate(songs) if i not in {i * len(songs) // SONGS_UNSEEN for i in range(SONGS_UNSEEN)}]
    jobs += [(f"fresh_m{i:02d}", MUSDB, z[left[i * len(left) // SONGS_FRESH]], 60) for i in range(SONGS_FRESH)]

    def one(job):
        name, url, entry, start = job
        if os.path.exists(f"{ref}/{name}.wav"):
            return
        if start is None:
            d = unpack(url, entry, entry[2])
        else:  # 12 seconds from one minute in; 44.1 kHz, 16 bit, stereo, 44-byte header
            d = unpack(url, entry, 44 + 176400 * 72)
            d = d[:44] + d[44 + 176400 * start : 44 + 176400 * (start + 12)]
            if len(d) < 1000000:
                return  # shorter than a minute: left out
        src = f"{raw}/{name}.wav"
        with open(src, "wb") as f:
            f.write(d)
        run = lambda *a: subprocess.run(["ffmpeg", "-nostats", "-y", "-t", "12", "-i", src, *a], capture_output=True, text=True, check=True).stderr
        loud = float(re.findall(r"I:\s+(-?[\d.]+) LUFS", run("-af", "ebur128=framelog=quiet", "-ac", "2", "-f", "null", "-"))[-1])
        run("-ac", "2", "-ar", "48000", "-af", f"volume={-23 - loud}dB", "-c:a", "pcm_s16le", "-bitexact", f"{ref}/{name}.wav")

    with ThreadPoolExecutor(4) as t:
        list(t.map(one, jobs))
    print(len(os.listdir(ref)), "clips ready")


main()
