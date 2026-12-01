"""Exports the drums U-Net of Spleeter's pretrained 4-stem model (MIT licence,
Deezer) to the compact float16 file Drumkit Clone loads at run time.

    curl -L -o 4stems.tar.gz https://github.com/deezer/spleeter/releases/download/v1.4.0/4stems.tar.gz
    mkdir 4stems && tar -xzf 4stems.tar.gz -C 4stems
    pip install tensorflow-cpu numpy
    python export_spleeter_drums.py 4stems/model ../Resources/drums-unet.bin

Format (little endian): "DKCU", uint32 version, uint32 tensor count, then per tensor:
uint32 name length, name bytes, uint32 ndims, uint32 dims..., float16 data.
"""
import struct, sys
import numpy as np
import tensorflow as tf

# The 4-stem graph builds one U-Net per stem in the order vocals, drums, bass, other;
# Keras numbers layers globally, so the drums net is the second set.
CONV = [f"conv2d_{i}" for i in range(7, 14)]                 # 6 encoder convs + final 4x4 conv
DECONV = [f"conv2d_transpose_{i}" for i in range(6, 12)]     # 6 decoder transposed convs
BN = [f"batch_normalization_{i}" for i in range(12, 24)]     # 6 encoder + 6 decoder

def main(ckpt, out):
    r = tf.train.load_checkpoint(ckpt)
    tensors = []
    for name in CONV + DECONV:
        tensors.append((name + "/kernel", r.get_tensor(name + "/kernel")))
        tensors.append((name + "/bias", r.get_tensor(name + "/bias")))
    for name in BN:
        for p in ("gamma", "beta", "moving_mean", "moving_variance"):
            tensors.append((f"{name}/{p}", r.get_tensor(f"{name}/{p}")))

    with open(out, "wb") as f:
        f.write(b"DKCU" + struct.pack("<II", 1, len(tensors)))
        total = 0
        for name, t in tensors:
            t = np.ascontiguousarray(t, dtype=np.float32)
            nb = name.encode()
            f.write(struct.pack("<I", len(nb)) + nb + struct.pack("<I", t.ndim) + struct.pack(f"<{t.ndim}I", *t.shape))
            f.write(t.astype("<f2").tobytes())
            total += t.size
    print(f"{len(tensors)} tensors, {total} parameters -> {out}")

if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
