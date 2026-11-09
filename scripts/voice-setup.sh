#!/bin/sh
# Run as yourself (no sudo): sh scripts/voice-setup.sh
# The island's voice input (hold the Copilot key, speak): a Python venv with
# OpenVINO, the helper (ai/*.py) and Parakeet TDT 0.6B v3 for OpenVINO
# (~1.2 GB, CC-BY-4.0, from Hugging Face), then one recognition so the NPU
# compiles the model now (~20 s) rather than on the first press.
# Needs the NPU driver and the render group first: sudo sh scripts/06-npu.sh
# Every step is skipped when already done, so the script can run again.
set -eu
cd "$(dirname "$0")/.."
AI="$HOME/.local/share/island-shell/ai"
VENV="$AI/venv"
MODEL="$HOME/.cache/island-shell/models/parakeet-tdt-0.6b-v3-ov"

if [ ! -x "$VENV/bin/python" ]; then
    echo "Creating $VENV"
    python3 -m venv "$VENV"
fi
if ! "$VENV/bin/python" -I -c 'import openvino, numpy, huggingface_hub' 2>/dev/null; then
    "$VENV/bin/pip" install --quiet --upgrade pip
    "$VENV/bin/pip" install --quiet openvino numpy huggingface_hub
fi
install -Dm644 ai/island_ai.py "$AI/island_ai.py"
install -Dm644 ai/parakeet.py "$AI/parakeet.py"

if [ ! -f "$MODEL/parakeet_encoder.bin" ]; then
    echo "Downloading Parakeet TDT 0.6B v3 (OpenVINO) to $MODEL"
    "$VENV/bin/python" -I -c "
from huggingface_hub import snapshot_download
snapshot_download('FluidInference/parakeet-tdt-0.6b-v3-ov', local_dir='$MODEL')
"
fi

if [ -e /dev/accel/accel0 ] && [ ! -r /dev/accel/accel0 ]; then
    echo 'The NPU is not readable yet: run sudo sh scripts/06-npu.sh and log in again.' >&2
fi
echo 'Compiling the model (the first time on the NPU takes ~20 s)…'
"$VENV/bin/python" -I "$AI/island_ai.py" --selftest
echo 'Voice input is ready: hold the Copilot key and speak.'
