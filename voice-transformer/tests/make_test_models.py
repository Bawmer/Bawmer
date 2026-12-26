"""Regenerates the small ONNX fixtures (pip install onnx). With --probe, prints Source/ProbeModel.inc."""
import sys
from pathlib import Path
import onnx
from onnx import TensorProto as T, helper as h


def model(nodes, shape, inits=(), meta=None):
    graph = h.make_graph(nodes, "g", [h.make_tensor_value_info("x", T.FLOAT, shape)],
                         [h.make_tensor_value_info("y", T.FLOAT, shape)], list(inits))
    m = h.make_model(graph, opset_imports=[h.make_opsetid("", 13)], ir_version=8)
    h.set_model_props(m, meta or {})
    onnx.checker.check_model(m)
    return m


if "--probe" in sys.argv:
    two = h.make_tensor("w", T.FLOAT, [1, 1, 1], [2.0])
    data = model([h.make_node("Conv", ["x", "w"], ["y"])], [1, 1, 8], [two]).SerializeToString()
    for i in range(0, len(data), 16):
        print(" ".join(f"0x{b:02x}," for b in data[i:i + 16]))
else:
    out = Path(__file__).parent / "models"
    half = h.make_tensor("half", T.FLOAT, [], [0.5])
    gain = [h.make_node("Mul", ["x", "half"], ["y"])]
    # dynamic length, resampled to 24 kHz
    onnx.save(model(gain, [1, 1, "n"], [half], {"sample_rate": "24000", "chunk_samples": "12000"}), out / "half_gain_24k.onnx")
    # fixed chunk at the default 48 kHz
    onnx.save(model(gain, [1, 4096], [half]), out / "half_gain_fixed.onnx")
    # not a waveform model: must be rejected
    onnx.save(model(gain, [1, 80, "n"], [half]), out / "mel_features.onnx")
