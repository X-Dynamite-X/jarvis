#!/usr/bin/env python3
"""Make the small Arabic speech-to-text model Jarvis tries before Whisper.

    python3 -m venv /tmp/asr && /tmp/asr/bin/pip install torch onnx onnxruntime
    /tmp/asr/bin/python scripts/quick_stt_model.py [--dir FOLDER]

Lemura's fine-tune for Arabic dialects (CC-BY-4.0, lemuralabs/lemura-arabic-asr-lite) comes
only as a NeMo checkpoint. It has the layers of NVIDIA's Arabic FastConformer (CC-BY-4.0),
which OpenVoiceOS exported to ONNX: this puts Lemura's weights in that file, makes them
8-bit (175 MB) and writes `model.int8.onnx` and `vocab.txt` to FOLDER (default:
~/.local/share/jarvis-rs/models/arabic-quick). Downloads about 900 MB. Needs curl.
"""
import argparse
import hashlib
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

import numpy as np
import onnx
import torch
from onnx import numpy_helper
from onnxruntime.quantization import QuantType, quantize_dynamic

HUB = "https://huggingface.co"
CHECKPOINT = (
    f"{HUB}/lemuralabs/lemura-arabic-asr-lite/resolve/78242ac9ab10da39b45389e70d37cb03b7e7de40/asr_final.nemo",
    "adfcd84f595abeea89fe0dc1de9df13a458b524787015612188949ff11dd9812",
)
EXPORT = (
    f"{HUB}/OpenVoiceOS-Model-Exports/stt_ar_fastconformer_hybrid_large_pc_v1.0_onnx/resolve/main/model.onnx",
    "8a8f9bf632e26dc9e19f44a253db3cc8bb25678e36a3535c73407bc4be5e2533",
)


def fetch(source: tuple[str, str], path: Path) -> Path:
    url, sha256 = source
    subprocess.run(["curl", "-fL", "--progress-bar", "--retry", "5", "-o", str(path), url], check=True)
    with path.open("rb") as file:
        if hashlib.file_digest(file, "sha256").hexdigest() != sha256:
            sys.exit(f"wrong checksum: {url}")
    return path


def member(archive: tarfile.TarFile, ending: str, folder: Path) -> Path:
    """The one file of the checkpoint with this ending, read without trusting its path."""
    found = [m for m in archive.getmembers() if m.isfile() and m.name.endswith(ending)]
    if len(found) != 1:
        sys.exit(f"{len(found)} files end in {ending}")
    path = folder / ending.lstrip("_")
    path.write_bytes(archive.extractfile(found[0]).read())
    return path


def graft(model: onnx.ModelProto, weights: dict[str, np.ndarray]) -> None:
    """Put every weight of the checkpoint in its place in the exported graph."""
    tensors = {t.name: t for t in model.graph.initializer}
    done = set()

    def put(name: str, value: np.ndarray) -> None:
        old = tensors[name]
        if list(old.dims) != list(value.shape):
            sys.exit(f"{name}: {list(old.dims)} is not {list(value.shape)}")
        value = np.ascontiguousarray(value).astype(numpy_helper.to_array(old).dtype)
        old.CopyFrom(numpy_helper.from_array(value, name))
        done.add(name)

    for name in tensors:
        if name in weights:
            put(name, weights[name])
    # The exporter renamed the rest: their layer is in the name of the node that uses them.
    for node in model.graph.node:
        layer = node.name.strip("/").rsplit("/", 1)[0].replace("/", ".")
        if layer.startswith(("layers", "pre_encode")):
            layer = "encoder." + layer
        for place, name in enumerate(node.input):
            if name not in tensors or name in done:
                continue
            if node.op_type == "MatMul" and layer + ".weight" in weights:
                put(name, weights[layer + ".weight"].T)
            elif node.op_type == "Conv" and layer.startswith("encoder.layers") and "depthwise_conv" in layer:
                # The exporter folded the batch norm that follows into the convolution.
                norm = layer.rsplit(".", 1)[0] + ".batch_norm."
                scale = weights[norm + "weight"] / np.sqrt(weights[norm + "running_var"] + 1e-5)
                if place == 1:
                    put(name, weights[layer + ".weight"] * scale[:, None, None])
                else:
                    bias = weights.get(layer + ".bias", 0) - weights[norm + "running_mean"]
                    put(name, bias * scale + weights[norm + "bias"])
            elif "decoder_layers" in name:
                put(name, weights[name.replace("ctc_decoder", "decoder")])
    missed = [n for n, t in tensors.items() if n not in done and np.prod(t.dims) > 16]
    if missed:
        sys.exit(f"{len(missed)} weights not replaced, such as {missed[:3]}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--dir", type=Path, default=Path.home() / ".local/share/jarvis-rs/models/arabic-quick")
    target = parser.parse_args().dir
    target.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as work:
        work = Path(work)
        with tarfile.open(fetch(CHECKPOINT, work / "lemura.nemo")) as archive:
            checkpoint = member(archive, "model_weights.ckpt", work)
            pieces = member(archive, "_tokenizer.vocab", work).read_text(encoding="utf8").splitlines()
        # weights_only: the checkpoint is a pickle, which could otherwise run code.
        weights = torch.load(checkpoint, map_location="cpu", weights_only=True)
        model = onnx.load(fetch(EXPORT, work / "export.onnx"))
        graft(model, {name: value.numpy() for name, value in weights.items()})
        onnx.save(model, work / "full.onnx")
        small = work / "small.onnx"
        quantize_dynamic(work / "full.onnx", small, weight_type=QuantType.QUInt8, op_types_to_quantize=["MatMul"], per_channel=True)
        vocab = [f"{line.split(chr(9))[0]} {n}" for n, line in enumerate(pieces)] + [f"<blk> {len(pieces)}"]
        (target / "vocab.txt").write_text("\n".join(vocab) + "\n", encoding="utf8")
        small.rename(target / "model.int8.onnx")
    print(f"saved in {target}")


if __name__ == "__main__":
    main()
