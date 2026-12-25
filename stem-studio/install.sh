#!/usr/bin/env bash
# Linux install. Creates .venv in this folder; needs https://docs.astral.sh/uv/
set -euo pipefail
cd "$(dirname "$0")"
uv venv --clear --python 3.12 .venv
export VIRTUAL_ENV="$PWD/.venv"
uv pip install --torch-backend auto torch
uv pip install --torch-backend auto --constraint constraints.txt ".${EXTRAS:-}"
uv pip install --no-deps transkun==2.0.1
.venv/bin/python -c "import torch; print('CUDA available:', torch.cuda.is_available())"
echo "Start with: $PWD/.venv/bin/stemstudio"
