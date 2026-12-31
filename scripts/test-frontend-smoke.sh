#!/usr/bin/env bash

set -Eeuo pipefail

image=${1:-wasm-pdf-frontend:ci}
container_name="wasm-pdf-frontend-smoke-$$"

fail() {
  printf 'test-frontend-smoke: %s\n' "$*" >&2
  exit 1
}

cleanup() {
  docker rm -f "$container_name" >/dev/null 2>&1 || true
}
trap cleanup EXIT

# 1. Validate NGINX configuration syntax inside the built image.
docker run --rm --add-host backend:127.0.0.1 --entrypoint nginx "$image" -t >/dev/null

# 2. Boot the hardened read-only frontend container on an ephemeral loopback port.
docker run --detach \
  --name "$container_name" \
  --add-host backend:127.0.0.1 \
  --publish 127.0.0.1::8080 \
  --read-only \
  --tmpfs /tmp:size=32m,mode=1777 \
  --cap-drop ALL \
  --security-opt no-new-privileges:true \
  "$image" >/dev/null

port=$(docker port "$container_name" 8080/tcp | head -n 1 | awk -F: '{print $NF}')
[[ -n $port ]] || fail "could not determine published port"
base_url="http://127.0.0.1:$port"

ready=false
for _ in $(seq 1 30); do
  if curl --fail --silent "$base_url/healthz" | grep -qx "ok"; then
    ready=true
    break
  fi
  sleep 0.5
done
[[ $ready == true ]] || fail "frontend container did not become healthy"

work_dir=$(mktemp -d)
cleanup_all() {
  rm -rf -- "$work_dir"
  cleanup
}
trap cleanup_all EXIT

# 3. Verify homepage HTML, SEO tags, JSON-LD, and strict security headers.
curl --fail --silent --dump-header "$work_dir/home.headers" \
  --output "$work_dir/home.html" "$base_url/"

grep -qi '^cross-origin-opener-policy: same-origin' "$work_dir/home.headers" || fail "missing COOP header"
grep -qi '^cross-origin-embedder-policy: require-corp' "$work_dir/home.headers" || fail "missing COEP header"
grep -qi '^cross-origin-resource-policy: same-origin' "$work_dir/home.headers" || fail "missing CORP header"
grep -qi '^x-content-type-options: nosniff' "$work_dir/home.headers" || fail "missing X-Content-Type-Options"
grep -qi '^x-frame-options: DENY' "$work_dir/home.headers" || fail "missing X-Frame-Options"
grep -qi '^content-security-policy:.*sha256-' "$work_dir/home.headers" || fail "missing hash-based CSP"
grep -qi "^content-security-policy:.*'wasm-unsafe-eval'" "$work_dir/home.headers" || fail "missing wasm-unsafe-eval in CSP"
grep -qi "^content-security-policy:.*manifest-src 'self'" "$work_dir/home.headers" || fail "missing manifest-src in CSP"
if grep -qiE "unsafe-inline|__INLINE_SCRIPT_HASHES__" "$work_dir/home.headers"; then
  fail "unsafe or unresolved CSP header"
fi

python3 - "$work_dir/home.html" <<'PY'
import json, sys
from html.parser import HTMLParser


class SeoParser(HTMLParser):
    def __init__(self):
        super().__init__()
        self.html_lang = None
        self.meta_props = {}
        self.meta_names = {}
        self.links = []
        self.in_jsonld = False
        self.jsonld_chunks = []

    def handle_starttag(self, tag, attrs):
        attr_map = dict(attrs)
        if tag == "html":
            self.html_lang = attr_map.get("lang")
        elif tag == "meta":
            if "property" in attr_map:
                self.meta_props[attr_map["property"]] = attr_map.get("content", "")
            if "name" in attr_map:
                self.meta_names[attr_map["name"]] = attr_map.get("content", "")
        elif tag == "link":
            self.links.append((attr_map.get("rel", ""), attr_map.get("href", "")))
        elif tag == "script" and attr_map.get("type", "").lower() == "application/ld+json":
            self.in_jsonld = True

    def handle_data(self, data):
        if self.in_jsonld:
            self.jsonld_chunks.append(data)

    def handle_endtag(self, tag):
        if tag == "script" and self.in_jsonld:
            self.in_jsonld = False


parser = SeoParser()
parser.feed(open(sys.argv[1], encoding="utf-8").read())

assert parser.html_lang == "ro", f"expected lang=ro, got {parser.html_lang!r}"
assert parser.meta_props.get("og:title"), "missing og:title"
assert parser.meta_props.get("og:image") == "/og-image.png", "missing og:image"
assert parser.meta_names.get("twitter:card") == "summary_large_image", "missing twitter:card"
assert parser.meta_names.get("description"), "missing meta description"
assert any(rel == "manifest" and href == "/manifest.webmanifest" for rel, href in parser.links), "missing webmanifest link"
assert any(rel == "icon" and href == "/favicon.svg" for rel, href in parser.links), "missing favicon link"

raw_jsonld = "".join(parser.jsonld_chunks).strip()
assert raw_jsonld, "missing JSON-LD script block"
graph = json.loads(raw_jsonld).get("@graph", [])
types = {item.get("@type") for item in graph}
assert {"WebApplication", "FAQPage"}.issubset(types), f"unexpected JSON-LD types: {types}"
webapp = next(item for item in graph if item.get("@type") == "WebApplication")
features = webapp.get("featureList", [])
assert len(features) == 27, f"expected 27 JSON-LD features, got {len(features)}"
PY

# 4. Verify all clean tool routes return 200 HTML.
for route in /merge /split /compress /delete-pages /images-to-pdf /page-numbers /metadata /rotate /reorder /crop /watermark /extract-text /extract-images /pdf-to-images /redact /encrypt /decrypt /sign /verify /annotate /fill-form /pdf-a /compare /n-up /bookmarks /ocr /flatten; do
  status=$(curl --silent --output /dev/null --write-out '%{http_code}' "$base_url$route")
  [[ $status == "200" ]] || fail "route $route returned HTTP $status"
done

# 5. Verify robots.txt, Host header sanitization, and sitemap.xml.
curl --fail --silent \
  --header "Host: pdf.example.com" \
  --header "X-Forwarded-Proto: https" \
  --output "$work_dir/robots.txt" \
  "$base_url/robots.txt"
grep -Fq "User-agent: *" "$work_dir/robots.txt" || fail "robots.txt missing User-agent"
grep -Fq "Disallow: /api/" "$work_dir/robots.txt" || fail "robots.txt missing /api/ disallow"
grep -Fq "Sitemap: https://pdf.example.com/sitemap.xml" "$work_dir/robots.txt" || fail "robots.txt missing Sitemap URL"

bad_host_status=$(curl --silent --output /dev/null --write-out '%{http_code}' \
  --header "Host: evil.example/<script>" \
  "$base_url/robots.txt")
[[ $bad_host_status == "400" ]] || fail "malformed Host header returned HTTP $bad_host_status instead of 400"

curl --fail --silent \
  --header "Host: bad_host.example" \
  --output "$work_dir/robots-forged.txt" \
  "$base_url/robots.txt"
if grep -Fq "bad_host.example" "$work_dir/robots-forged.txt"; then
  fail "robots.txt reflected non-RFC Host header"
fi
grep -Fq "Sitemap: http://localhost/sitemap.xml" "$work_dir/robots-forged.txt" || fail "non-RFC Host did not fall back safely"

curl --fail --silent \
  --header "Host: pdf.example.com" \
  --header "X-Forwarded-Proto: https" \
  --output "$work_dir/sitemap.xml" \
  "$base_url/sitemap.xml"
python3 - "$work_dir/sitemap.xml" <<'PY'
import sys, xml.etree.ElementTree as ET

root = ET.parse(sys.argv[1]).getroot()
ns = {"sm": "http://www.sitemaps.org/schemas/sitemap/0.9"}
locs = {el.text for el in root.findall("sm:url/sm:loc", ns)}
expected = {
    "https://pdf.example.com/",
    "https://pdf.example.com/merge",
    "https://pdf.example.com/split",
    "https://pdf.example.com/compress",
    "https://pdf.example.com/delete-pages",
    "https://pdf.example.com/images-to-pdf",
    "https://pdf.example.com/page-numbers",
    "https://pdf.example.com/metadata",
    "https://pdf.example.com/rotate",
    "https://pdf.example.com/reorder",
    "https://pdf.example.com/crop",
    "https://pdf.example.com/watermark",
    "https://pdf.example.com/extract-text",
    "https://pdf.example.com/extract-images",
    "https://pdf.example.com/pdf-to-images",
    "https://pdf.example.com/redact",
    "https://pdf.example.com/encrypt",
    "https://pdf.example.com/decrypt",
    "https://pdf.example.com/sign",
    "https://pdf.example.com/verify",
    "https://pdf.example.com/annotate",
    "https://pdf.example.com/fill-form",
    "https://pdf.example.com/pdf-a",
    "https://pdf.example.com/compare",
    "https://pdf.example.com/n-up",
    "https://pdf.example.com/bookmarks",
    "https://pdf.example.com/ocr",
    "https://pdf.example.com/flatten",
}
missing = expected - locs
assert not missing, f"sitemap missing URLs: {missing}"
PY

# 6. Verify PWA manifest, brand images, and Web Worker WASM artifacts.
curl --fail --silent "$base_url/manifest.webmanifest" | jq -e '.icons | length >= 3' >/dev/null

# Verify pinned, same-origin OCR language assets rather than CDN fallback.
for lang in eng ron; do
  curl --fail --silent --show-error --output "$work_dir/$lang.traineddata" "$base_url/assets/ocr/$lang.traineddata"
done
printf '%s  %s\n' \
  '7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2' "$work_dir/eng.traineddata" \
  '9adfde6b51ba4b97efd10ea37c3070fd3fc2bad7815e81f5c3c198cd96216cc9' "$work_dir/ron.traineddata" \
  | sha256sum --check --strict >/dev/null
for asset in \
  /assets/ocr/tesseract.esm.min.js /assets/ocr/worker.min.js \
  /assets/ocr/tesseract-core-lstm.wasm.js /assets/ocr/tesseract-core-simd-lstm.wasm.js \
  /assets/ocr/tesseract-core-relaxedsimd-lstm.wasm.js /assets/pdf-worker/ocr.js \
  /assets/pdf-worker/ocr-recognizer.js; do
  curl --fail --silent --show-error --output /dev/null "$base_url$asset"
done

for asset in \
  "/favicon.svg:image/svg+xml" \
  "/og-image.png:image/png" \
  "/icon-192.png:image/png" \
  "/icon-512.png:image/png" \
  "/assets/pdf-worker/worker.js:javascript" \
  "/assets/pdf-worker/pdf_worker.js:javascript" \
  "/assets/pdf-worker/pdf_worker_bg.wasm:application/wasm"; do
  path=${asset%%:*}
  expected_mime=${asset##*:}
  headers=$(curl --fail --silent --head "$base_url$path")
  printf '%s' "$headers" | grep -qi "^content-type:.*$expected_mime" || \
    fail "$path did not return expected content-type ($expected_mime)"
done

wasm_size=$(curl --fail --silent --output /dev/null --write-out '%{size_download}' \
  "$base_url/assets/pdf-worker/pdf_worker_bg.wasm")
(( wasm_size > 10000 )) || fail "pdf_worker_bg.wasm unexpectedly small ($wasm_size bytes)"

printf 'frontend smoke tests passed (worker wasm: %s bytes)\n' "$wasm_size"
