#!/usr/bin/env bash
# rfn installation script
# Usage: ./install.sh [--features "image-preview,pdf-preview,archive-preview"]

set -euo pipefail

FEATURES="image-preview,pdf-preview,archive-preview"
BINARY_NAME="rfn"
INSTALL_DIR="${HOME}/.local/bin"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --features)
      if [[ $# -lt 2 ]]; then
        echo "--features needs the list of the features" >&2
        exit 2
      fi
      FEATURES="$2"
      shift 2
      ;;
    --features=*)
      FEATURES="${1#*=}"
      shift
      ;;
    -h|--help)
      echo "Usage: ./install.sh [--features \"image-preview,pdf-preview,archive-preview\"]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

echo "Building rfn with features: ${FEATURES}..."
cargo build --release --features "${FEATURES}"

echo "Installing to ${INSTALL_DIR}/${BINARY_NAME}..."
install -Dm755 "target/release/${BINARY_NAME}" "${INSTALL_DIR}/${BINARY_NAME}"

# Check if install dir is in PATH
if [[ ":${PATH}:" != *":${INSTALL_DIR}:"* ]]; then
  echo "Warning: ${INSTALL_DIR} is not in your PATH"
  echo "Add this to your shell config (.bashrc, .zshrc, etc.):"
  echo "  export PATH=\"\${HOME}/.local/bin:\${PATH}\""
fi

echo "rfn installed to ${INSTALL_DIR}/${BINARY_NAME}"
echo "Run 'rfn --help' to get started"
