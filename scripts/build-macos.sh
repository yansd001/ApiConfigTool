#!/bin/bash
set -euo pipefail

if [[ "$(uname -s)" != Darwin ]]; then
  echo '请在 macOS 的终端中运行此脚本。' >&2
  exit 1
fi

cd "$(dirname "$0")/.."
if ! xcrun --find clang >/dev/null 2>&1; then
  echo '请先执行 xcode-select --install，等待命令行工具安装完成后重试。' >&2
  exit 1
fi
for tool in node npm rustc cargo; do
  if ! command -v "$tool" >/dev/null; then
    echo "缺少 $tool，请按 README 安装 Node.js 和 Rust stable 后重试。" >&2
    exit 1
  fi
done

npm ci
# Sign the local bundle ad hoc so it runs without a Developer ID certificate.
npm run tauri -- build --bundles app,dmg --config '{"bundle":{"macOS":{"signingIdentity":"-"}}}'
