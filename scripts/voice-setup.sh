#!/bin/sh
# Run as yourself (no sudo): sh scripts/voice-setup.sh
# The island's voice input (hold the Copilot key, speak) and its reading of
# text off the screen (Ctrl with the Copilot key): a Python venv with
# OpenVINO, the helper (ai/*.py), Parakeet TDT 0.6B v3 for OpenVINO
# (~1.2 GB, CC-BY-4.0, from Hugging Face) and PP-OCRv5's detector and East
# Slavic recogniser (~13 MB, Apache-2.0), then one run of each so the NPU
# compiles the models now (~20 s) rather than on the first press.
# Needs the NPU driver and the render group first: sudo sh scripts/06-npu.sh
# Every step is skipped when already done, so the script can run again.
set -eu
cd "$(dirname "$0")/.."
AI="$HOME/.local/share/island-shell/ai"
VENV="$AI/venv"
MODEL="$HOME/.cache/island-shell/models/parakeet-tdt-0.6b-v3-ov"
MODEL_EN="$HOME/.cache/island-shell/models/parakeet-tdt-0.6b-v2-ov"
OCR="$HOME/.cache/island-shell/models/ppocr-v5"

if [ ! -x "$VENV/bin/python" ]; then
    echo "Creating $VENV"
    python3 -m venv "$VENV"
fi
if ! "$VENV/bin/python" -I -c 'import openvino, numpy, huggingface_hub, cv2, yaml' 2>/dev/null; then
    "$VENV/bin/pip" install --quiet --upgrade pip
    "$VENV/bin/pip" install --quiet openvino numpy huggingface_hub opencv-python-headless pyyaml
fi
install -Dm644 ai/island_ai.py "$AI/island_ai.py"
install -Dm644 ai/parakeet.py "$AI/parakeet.py"
install -Dm644 ai/ocr.py "$AI/ocr.py"

if [ ! -f "$MODEL/parakeet_encoder.bin" ]; then
    echo "Downloading Parakeet TDT 0.6B v3 (OpenVINO) to $MODEL"
    "$VENV/bin/python" -I -c "
from huggingface_hub import snapshot_download
snapshot_download('FluidInference/parakeet-tdt-0.6b-v3-ov', local_dir='$MODEL')
"
fi

# English only, for a hold with Alt (the multilingual model writes English
# said with an accent in Cyrillic)
if [ ! -f "$MODEL_EN/parakeet_encoder.bin" ]; then
    echo "Downloading Parakeet TDT 0.6B v2, English (OpenVINO, ~1.2 GB) to $MODEL_EN"
    "$VENV/bin/python" -I -c "
from huggingface_hub import snapshot_download
snapshot_download('FluidInference/parakeet-tdt-0.6b-v2-ov', local_dir='$MODEL_EN')
"
fi

if [ ! -f "$OCR/det.onnx" ] || [ ! -f "$OCR/rec.onnx" ] || [ ! -f "$OCR/rec.yml" ]; then
    echo "Downloading PP-OCRv5 (detector, East Slavic recogniser) to $OCR"
    mkdir -p "$OCR"
    "$VENV/bin/python" -I -c "
import shutil
from huggingface_hub import hf_hub_download
for repo, name, to in (('PaddlePaddle/PP-OCRv5_mobile_det_onnx', 'inference.onnx', 'det.onnx'),
                       ('PaddlePaddle/eslav_PP-OCRv5_mobile_rec_onnx', 'inference.onnx', 'rec.onnx'),
                       ('PaddlePaddle/eslav_PP-OCRv5_mobile_rec_onnx', 'inference.yml', 'rec.yml')):
    shutil.copyfile(hf_hub_download(repo, name), '$OCR/' + to)
"
fi

if [ -e /dev/accel/accel0 ] && [ ! -r /dev/accel/accel0 ]; then
    echo 'The NPU is not readable yet: run sudo sh scripts/06-npu.sh and log in again.' >&2
fi
echo 'Compiling the models (the first time on the NPU takes ~20 s)…'
"$VENV/bin/python" -I "$AI/island_ai.py" --selftest
"$VENV/bin/python" -I "$AI/island_ai.py" --selftest NPU en
"$VENV/bin/python" -I "$AI/island_ai.py" --ocr-selftest
echo 'Voice input is ready: hold the Copilot key and speak.'
echo 'Text off the screen: Ctrl with the Copilot key, then drag a rectangle.'
