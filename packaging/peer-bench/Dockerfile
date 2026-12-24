# H6e: Reproducible disconnected Linux 6-peer benchmark environment.
# Versions aligned with DC-023 (docs/research/engineering-continuation.md).
# Build (host with Docker daemon running + network):
#   docker build -t devcode-peer-bench:1 -f packaging/peer-bench/Dockerfile .
# Run (disconnected, dummy credentials only, retain results):
#   docker run --rm --network none \
#     -v /path/to/linux-devcode:/usr/local/bin/devcode:ro \
#     -v "$PWD/results:/results" \
#     devcode-peer-bench:1 python3 /bench/peer_probe.py --mode multi-turn

FROM python:3.11-slim-bookworm

RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates curl git libdbus-1-3 ripgrep xz-utils \
    && rm -rf /var/lib/apt/lists/*

# Install Node 22.24.0 (matches DC-023 environment).
ARG NODE_VERSION=22.24.0
ARG TARGETARCH
RUN case "${TARGETARCH}" in \
      arm64) NODE_ARCH=arm64 ;; \
      amd64) NODE_ARCH=x64 ;; \
      *) echo "unsupported arch: ${TARGETARCH}" >&2; exit 1 ;; \
    esac \
    && curl -fsSL "https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-${NODE_ARCH}.tar.xz" \
      | tar -xJ -C /usr/local --strip-components=1

# Pin Python tokenizer & Aider CLI and preload cl100k_base cache for offline runs.
RUN pip install --no-cache-dir \
      tiktoken==0.12.0 \
      aider-chat==0.86.2 \
    && python3 -c "import tiktoken; tiktoken.get_encoding('cl100k_base')"

# Pin Node-based peer CLIs to DC-023 benchmark versions.
RUN npm install -g \
      @openai/codex@0.177.3 \
      @anthropic-ai/claude-code@2.1.346 \
      @google/gemini-cli@0.73.0 \
      @mariozechner/pi-coding-agent@0.73.1 \
      opencode-ai@1.19.6 \
    && npm cache clean --force

RUN mkdir -p /bench /results
COPY docs/research/peer_probe.py /bench/peer_probe.py
COPY docs/research/peer_wire.py /bench/peer_wire.py

ENV CI=true \
    TERM=dumb \
    LANG=C.UTF-8 \
    NO_COLOR=1 \
    DEVCODE_CREDENTIALS_STORE=file \
    DEVCODE_STREAM=0

WORKDIR /results
CMD ["python3", "/bench/peer_probe.py", "--mode", "multi-turn"]
