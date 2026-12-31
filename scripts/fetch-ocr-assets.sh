#!/usr/bin/env bash
set -Eeuo pipefail

output=${1:?Usage: fetch-ocr-assets.sh OUTPUT_DIRECTORY}
mkdir -p "$output"
work=$(mktemp -d "$output/.fetch.XXXXXX")
trap 'rm -rf -- "$work"' EXIT

# Tesseract.js 7.0.0, matching WASM core, and tessdata_fast 4.1.0.
# Fetch only build-time artifacts. Runtime requests use self-hosted assets.
download() {
  local url=$1 file=$2 checksum=$3
  curl --fail --location --silent --show-error --retry 3 "$url" --output "$work/$file"
  printf '%s  %s\n' "$checksum" "$work/$file" | sha256sum --check --strict
}

download 'https://registry.npmjs.org/tesseract.js/-/tesseract.js-7.0.0.tgz' tesseract.tgz 9a93bf51c3387f945d10a24bf8b3a4bf2e45c7c7161b8242aafbaf9d3c4b606a
download 'https://registry.npmjs.org/tesseract.js-core/-/tesseract.js-core-7.0.0.tgz' core.tgz ba584355515eaff877552022853c0e71f2cb70466e759d1d6940484929718ee0

models='https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/65727574dfcd264acbb0c3e07860e4e9e9b22185'
download "$models/eng.traineddata" eng.traineddata 7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2
download "$models/ron.traineddata" ron.traineddata 9adfde6b51ba4b97efd10ea37c3070fd3fc2bad7815e81f5c3c198cd96216cc9
download "$models/LICENSE" tessdata-LICENSE cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30

# Extract explicit files from the verified archives, including license notices.
mkdir -p "$work/assets"
for file in tesseract.esm.min.js worker.min.js tesseract.min.js.LICENSE.txt worker.min.js.LICENSE.txt; do
  tar -xOzf "$work/tesseract.tgz" "package/dist/$file" > "$work/assets/$file"
done
tar -xOzf "$work/tesseract.tgz" package/LICENSE.md > "$work/assets/tesseract-LICENSE.md"
tar -xOzf "$work/core.tgz" package/LICENSE > "$work/assets/core-LICENSE"
for variant in lstm simd-lstm relaxedsimd-lstm; do
  for extension in wasm.js wasm; do
    file="tesseract-core-$variant.$extension"
    tar -xOzf "$work/core.tgz" "package/$file" > "$work/assets/$file"
  done
done
install -m 0644 "$work/eng.traineddata" "$work/ron.traineddata" "$work/tessdata-LICENSE" "$work/assets/"
install -m 0644 "$work/assets/"* "$output/"
