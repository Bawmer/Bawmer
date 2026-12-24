"""Turn the published BTC chord weights into stemstudio/assets/btc_chords.npz.

    python tools/convert_btc.py BTC-ISMIR19/test/btc_model_large_voca.pt stemstudio/assets/btc_chords.npz

Source: https://github.com/jayg996/BTC-ISMIR19 (MIT). The file is an old-style PyTorch pickle, which could
run code when loaded normally. This reader only knows the six names needed to rebuild arrays, refuses every
other one, and never calls torch.load.
"""
import codecs
import hashlib
import pickle
import sys
from collections import OrderedDict

import numpy as np

SHA256 = "1673d23f8f9a55ae7f9e8b80a51da616debb22675b8d8b67ea6ce0ef37b0ab51"
RENAME = [("self_attn_layers.embedding_proj", "embed"), ("self_attn_layers.self_attn_layers.", "layers."),
          ("self_attn_layers.layer_norm", "norm"), ("output_layer.output_projection", "head"),
          ("backward_attn_block", "back"), ("attn_block", "forth"), (".linear.", ".join."),
          ("multi_head_attention.query_linear", "q"), ("multi_head_attention.key_linear", "k"),
          ("multi_head_attention.value_linear", "v"), ("multi_head_attention.output_linear", "out"),
          ("layer_norm_mha", "norm1"), ("layer_norm_ffn", "norm2"),
          ("positionwise_convolution.layers.0.conv", "conv1"), ("positionwise_convolution.layers.1.conv", "conv2")]


class Tensor:
    def __init__(self, storage, offset, shape, strides, *_):
        self.storage, self.offset, self.shape, self.strides = storage, offset, shape, strides


ALLOWED = {
    ("torch._utils", "_rebuild_tensor_v2"): Tensor,
    ("torch", "FloatStorage"): "float32",
    ("collections", "OrderedDict"): OrderedDict,
    ("numpy.core.multiarray", "scalar"): lambda dtype, raw: np.frombuffer(raw, dtype)[0],
    ("numpy", "dtype"): np.dtype,
    ("_codecs", "encode"): lambda text, encoding: codecs.encode(text, "latin1"),
}


class Reader(pickle.Unpickler):
    def find_class(self, module, name):
        try:
            return ALLOWED[module, name]
        except KeyError:
            raise pickle.UnpicklingError(f"refused: {module}.{name}") from None

    def persistent_load(self, pid):  # ("storage", type, key, device, size, view)
        return pid[2]


def main(source: str, target: str) -> None:
    with open(source, "rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != SHA256:
            sys.exit("This is not the file the converter was written for.")
        f.seek(0)
        _, _, _, checkpoint, keys = (Reader(f).load() for _ in range(5))
        storages = {}
        for key in keys:
            count = int.from_bytes(f.read(8), "little")
            storages[key] = np.frombuffer(f.read(count * 4), "<f4")

    out = {"mean": np.float32(checkpoint["mean"]), "std": np.float32(checkpoint["std"])}
    for name, t in checkpoint["model"].items():
        if "lstm" in name:
            continue  # present in the checkpoint, unused by the model
        for old, new in RENAME:
            name = name.replace(old, new)
        view = np.lib.stride_tricks.as_strided(storages[t.storage][t.offset:], t.shape, [4 * s for s in t.strides])
        out[name] = view.astype(np.float16)
    np.savez_compressed(target, **out)


if __name__ == "__main__":
    main(*sys.argv[1:])
