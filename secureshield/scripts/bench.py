#!/usr/bin/env python3
"""Phase 1 scan-throughput benchmark.

Builds a synthetic corpus (text, random binaries, small PE-like files, ZIPs),
then measures a cold scan (cache disabled) and a warm re-scan (verdict cache).
Usage: scripts/bench.py [--files N] [--mib TOTAL] [--keep DIR]
"""
import argparse, json, os, random, subprocess, tempfile, time, zipfile, shutil, pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent

def corpus(dirpath, n_files, total_mib, rng):
    sizes = [rng.lognormvariate(10, 1.6) for _ in range(n_files)]   # long-tailed, median ~22 KiB
    scale = total_mib * 1024 * 1024 / sum(sizes)
    for i, s in enumerate(sizes):
        size = max(16, int(s * scale))
        sub = dirpath / f"d{i % 97:02d}" / f"e{i % 13}"
        sub.mkdir(parents=True, exist_ok=True)
        kind = i % 10
        if kind < 4:
            p = sub / f"doc{i}.txt"
            words = b"lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor "
            p.write_bytes((words * (size // len(words) + 1))[:size])
        elif kind < 8:
            p = sub / f"blob{i}.bin"
            p.write_bytes(rng.randbytes(size))
        elif kind == 8:
            p = sub / f"tool{i}.exe"
            p.write_bytes(b"MZ" + b"\0" * 58 + (64).to_bytes(4, "little") + b"PE\0\0" + rng.randbytes(max(0, size - 68)))
        else:
            p = sub / f"pack{i}.zip"
            with zipfile.ZipFile(p, "w", zipfile.ZIP_DEFLATED) as z:
                for j in range(5):
                    z.writestr(f"f{j}.txt", (b"zip member %d " % j) * (size // 60 + 1))

def run(ssctl, data, target, *extra):
    t = time.perf_counter()
    out = subprocess.run([ssctl, "--data-dir", data, "scan", "--json", *extra, target], capture_output=True, text=True)
    dt = time.perf_counter() - t
    if out.returncode not in (0, 1):
        raise SystemExit(out.stderr)
    return dt, json.loads(out.stdout)

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--files", type=int, default=20000)
    ap.add_argument("--mib", type=int, default=1024)
    ap.add_argument("--keep")
    a = ap.parse_args()
    subprocess.run(["cargo", "build", "--release", "-q", "--bin", "ssctl"], cwd=ROOT, check=True)
    ssctl = str(ROOT / "target/release/ssctl")
    work = pathlib.Path(a.keep or tempfile.mkdtemp(prefix="ss-bench-"))
    data, keys, files = work / "data", work / "keys", work / "files"
    try:
        if not files.exists():
            corpus(files, a.files, a.mib, random.Random(42))
        if not (data / "signatures/current.ssdb").exists():
            sh = lambda *c: subprocess.run([ssctl, "--data-dir", str(data), *c], check=True, capture_output=True)
            sh("sigdb", "keygen", "--out", str(keys))
            sh("sigdb", "trust", str(keys / "signing.pub"))
            sh("sigdb", "build", "--rules", str(ROOT / "signatures/baseline.yar"), "--hashes", str(ROOT / "signatures/hashes.json"),
               "--version", "1", "--key", str(keys / "signing.key"), "--out", str(work / "b.ssdb"))
            sh("sigdb", "install", str(work / "b.ssdb"))
        cold_t, cold = run(ssctl, str(data), str(files), "--no-cache")
        _, _ = run(ssctl, str(data), str(files))          # populate cache
        warm_t, warm = run(ssctl, str(data), str(files))
        mib = cold["bytes_scanned"] / 2**20
        print(f"cpus               {os.cpu_count()}")
        print(f"corpus             {cold['files_scanned']} files, {mib:.0f} MiB")
        print(f"cold scan          {cold_t:.2f} s  ->  {cold['files_scanned']/cold_t:,.0f} files/s, {mib/cold_t:,.0f} MiB/s")
        print(f"warm scan (cache)  {warm_t:.2f} s  ->  {warm['cache_hits']} cache hits")
        print(f"detections         {len(cold['threats'])} (expected: heuristic hits on random 'PE' files only)")
        est = 500 * 1024 / (mib / cold_t) / 60
        print(f"extrapolated 500 GB cold full scan: {est:.0f} min (page-cache warm; real disks are I/O bound)")
    finally:
        if not a.keep:
            shutil.rmtree(work, ignore_errors=True)

if __name__ == "__main__":
    main()
