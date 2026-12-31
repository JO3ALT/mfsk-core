"""Replay identical FT8 slots through three independent Linux decoders."""
import argparse
import concurrent.futures
import gzip
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import wave

ROOT = Path(__file__).resolve().parents[3]
ASSETS = ROOT / "embedded-poc/assets"
WSJT = ROOT / "references/wsjtx/wsjtx-3.3.0-beta14-linux-x86_64-jt9"
JTDX = ROOT / "references/jtdx/usr"


def recordings():
    paths = [ROOT / "references/wsjtx/210703_133430.wav",
             *sorted(ASSETS.glob("191111*.wav")), *sorted(ASSETS.glob("websdr*.wav")),
             *sorted(ASSETS.glob("ft8_lib_busy/*.wav"))]
    seen = set()
    for path in paths:
        with wave.open(str(path)) as wav:
            if wav.getparams()[:4] != (1, 2, 12000, 180000):
                raise ValueError(f"unexpected slot format in {path}")
            pcm = wav.readframes(180000)
        key = hashlib.sha256(pcm).digest()
        if key not in seen:
            seen.add(key)
            yield path.stem, pcm, None


MESSAGES = (
    "CQ K1ABC FN42", "W9XYZ K6ABC -16", "JA1ABC JA3XYZ R-12", "CQ VK2ABC QF56",
    "F4ABC G3XYZ RR73", "CQ DL1ABC JO31", "K7ABC N2XYZ 73", "VE3ABC W5XYZ RRR",
    "CQ JH1XYZ PM95", "K8XYZ JA5ABC +02", "K2ABC KC1XYZ R+01", "CQ ZL1XYZ RF73",
)


def synthetic(args):
    import numpy as np

    rng = np.random.default_rng(args.seed)
    sigma = 2000
    for n in range(args.synthetic + args.noise):
        samples = rng.normal(0, sigma, 180000)
        truth = []
        if n < args.synthetic:
            # Eight isolated stations and two pairs overlapping in frequency.
            frequencies = [*range(320, 2160, 230), 2360, 2373, 2720, 2743]
            levels = [*range(-15, -23, -1), 5, -15, 0, -18]
            for i, (hz, snr) in enumerate(zip(frequencies, levels)):
                text = MESSAGES[(i + n) % len(MESSAGES)]
                freq = hz + rng.uniform(-3.125, 3.125)
                start = int(rng.integers(1800, 10201))
                raw = subprocess.check_output([args.rust, text, str(freq)])
                signal = np.frombuffer(raw, dtype="<i2")
                if args.fading:
                    # Independent AM fading and linear drift about the middle
                    # frequency. Preserve mean transmitted power in each frame.
                    t = (np.arange(signal.size) - signal.size / 2) / 12000
                    fade = 1 + .75 * np.cos(2 * np.pi * (rng.uniform(.1, 1.) * t + rng.random()))
                    drift = rng.uniform(-1.5, 1.5) / (signal.size / 12000)
                    spectrum = np.fft.fft(signal)
                    spectrum[1:signal.size // 2] *= 2
                    spectrum[signal.size // 2 + 1:] = 0
                    analytic = np.fft.ifft(spectrum)
                    signal = (analytic * np.exp(1j * np.pi * drift * t**2)).real
                    signal *= fade / np.sqrt(np.mean(fade**2))
                # SNR uses 2500 Hz reference bandwidth. Noise spans 0..6000 Hz.
                peak = sigma * (2 * 2500 / 6000)**0.5 * 10**(snr / 20)
                samples[start:start+len(signal)] += signal * (peak / 30000)
                truth.append([freq, start / 12000 - .5, text, snr, "isolated" if i < 8 else "pair"])
        pcm = np.clip(samples.round(), -32768, 32767).astype("<i2").tobytes()
        yield f"{'mix' if truth else 'noise'}-{n:04}", pcm, truth


def run(command, pcm, folder):
    result = subprocess.run(command, input=pcm, capture_output=True, cwd=folder, timeout=90,
                            env=dict(os.environ, LD_LIBRARY_PATH=str(WSJT / "lib")))
    if result.returncode:
        raise RuntimeError(f"{command}: {result.stderr.decode(errors='replace')}")
    return result.stdout.decode()


def reference(folder, pcm, jtdx):
    path = folder / "260101_120000.wav"
    with wave.open(str(path), "wb") as wav:
        wav.setparams((1, 2, 12000, 180000, "NONE", ""))
        wav.writeframes(pcm)
    ws = run([WSJT / "bin/jt9", "-8", "-d", "3", "-w", "0", "-L", "200", "-H", "3000", path], None, folder)
    jt = run([jtdx, JTDX / "bin/jtdxjt9", JTDX / "share/jtdx"], pcm, folder)
    rows = {}
    for name, output, first, last in [("wsjt", ws, 24, 61), ("jtdx", jt, 23, 49)]:
        if "<DecodeFinished>" not in output or "broken?" in output:
            raise RuntimeError(output)
        rows[name] = [[int(line[15:20]), float(line[10:15]), line[first:last].strip()]
                      for line in output.splitlines() if line[21:22] == "~"]
        if not rows[name] and " ~ " in output:
            raise ValueError(output)
    return rows


def compare(name, pcm, truth, args):
    with tempfile.TemporaryDirectory() as directory:
        folder = Path(directory)
        cache = args.cache / (hashlib.sha256(pcm).hexdigest() + ".json") if args.cache else None
        if cache and cache.exists():
            rows = json.loads(cache.read_text())
        else:
            rows = reference(folder, pcm, args.jtdx)
            if cache:
                cache.write_text(json.dumps(rows))
        for row in rows["wsjt"]:
            if len(row[2]) == 37 and row[2].endswith("  ?"):
                row[2] = row[2][:-1].rstrip()  # WSJT-X uncertainty marker
        output = run([args.rust] + (["--baseline"] if args.baseline else []), pcm, folder)
        rows["rust"] = []
        for line in output.splitlines():
            frequency, dt, snr, method, message = line.split("\t")
            rows["rust"].append([float(frequency), float(dt), message, float(snr), method])
    if truth is not None:
        rows["truth"] = truth
    return name, rows


def texts(rows):
    return {" ".join(row[2].split()) for row in rows}


def match(row, ref):
    return (row[2].split() == ref[2].split() and abs(row[0] - ref[0]) <= 3.125
            and abs(row[1] - ref[1]) <= .16)


def score(results):
    print(f"Mixed slots: {sum(bool(row['truth']) for row in results.values())}, "
          f"noise slots: {sum(not row['truth'] for row in results.values())}")
    for engine in ("wsjt", "jtdx", "rust"):
        correct = isolated = pairs = wrong = noise = total = 0
        for rows in results.values():
            unmatched = rows["truth"].copy()
            total += len(unmatched)
            for row in rows[engine]:
                ref = next((x for x in unmatched if match(row, x)), None)
                if ref:
                    unmatched.remove(ref)
                    correct += 1
                    isolated += ref[4] == "isolated"
                    pairs += ref[4] == "pair"
                elif rows["truth"]:
                    wrong += 1
                else:
                    noise += 1
        print(f"{engine:<6} {correct}/{total}  isolated={isolated}  pairs={pairs}  "
              f"unmatched={wrong}  noise={noise}")


def report(results):
    totals = [0] * 8
    consensus = matched = 0
    print("slot                       WSJT  JTDX  Rust   R∩W   R∩J   W∩J R∩W∩J R-only")
    for name, rows in results.items():
        w, j, r = (texts(rows[key]) for key in ("wsjt", "jtdx", "rust"))
        counts = [len(group) for group in (w, j, r, r & w, r & j, w & j, r & w & j, r - (w | j))]
        totals = [a + b for a, b in zip(totals, counts)]
        print(f"{name:<26}", " ".join(f"{n:5}" for n in counts))
        for msg in w & j:
            pairs = [(a, b) for a in rows["wsjt"] for b in rows["jtdx"]
                     if " ".join(a[2].split()) == msg and match(a, b)]
            if pairs:
                consensus += 1
                matched += any(match(x, a) and match(x, b)
                               for a, b in pairs for x in rows["rust"])
    print(f"{'Total':<26}", " ".join(f"{n:5}" for n in totals))
    print(f"Common with frequency and DT constraints: {matched}/{consensus}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rust", type=Path, help="path to the measure example")
    parser.add_argument("--jtdx", type=Path, help="path to the jtdx_slot driver")
    parser.add_argument("--cache", type=Path, help="reuse reference outputs with the same versions and settings")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--baseline", action="store_true", help="run the previous Deep preset")
    parser.add_argument("--fading", action="store_true", help="apply AM fading and linear drift to synthetic stations")
    parser.add_argument("--synthetic", type=int, default=0, help="generate mixed slots instead of playing recordings")
    parser.add_argument("--noise", type=int, default=0, help="generate noise-only slots")
    parser.add_argument("--seed", type=int, default=163)
    parser.add_argument("--output", type=Path, help="write decoded rows to .json or .json.gz")
    parser.add_argument("--read", type=Path, help="score a previously saved file without running decoders")
    args = parser.parse_args()
    if args.read:
        data = args.read.read_bytes()
        results = json.loads(gzip.decompress(data) if args.read.suffix == ".gz" else data)
        if all("truth" in row for row in results.values()):
            score(results)
        else:
            report(results)
        return
    if not (args.rust and args.jtdx and args.output):
        parser.error("provide --rust, --jtdx and --output or use --read")
    if args.synthetic < 0 or args.noise < 0 or args.jobs < 1 or (args.fading and not args.synthetic):
        parser.error("check slot counts, --jobs and --fading (requires --synthetic)")
    args.rust = args.rust.resolve()
    args.jtdx = args.jtdx.resolve()
    if args.cache:
        args.cache.mkdir(exist_ok=True, parents=True)
    simulate = args.synthetic or args.noise
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        inputs = synthetic(args) if simulate else recordings()
        results = dict(pool.map(lambda item: compare(*item, args), inputs))
    if args.output.suffix == ".gz":
        args.output.write_bytes(gzip.compress(json.dumps(results).encode(), mtime=0))
    else:
        args.output.write_text(json.dumps(results, indent=2))
    if simulate:
        score(results)
    else:
        report(results)


if __name__ == "__main__":
    main()
