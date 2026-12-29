#!/usr/bin/env bash

set -Eeuo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
renderer="$repo_root/scripts/render-nginx-csp.sh"
nginx_template="$repo_root/infra/nginx/nginx.conf"

work_dir=$(mktemp -d)
cleanup() {
  rm -rf -- "$work_dir"
}
trap cleanup EXIT

# 1. Executable inline script is hashed while application/ld+json is skipped.
cat >"$work_dir/with-jsonld.html" <<'HTML'
<!doctype html>
<html>
  <head>
    <script type="application/ld+json">{"@context":"https://schema.org","@type":"WebApplication"}</script>
    <script>window.__boot = 1;</script>
  </head>
</html>
HTML

"$renderer" "$work_dir/with-jsonld.html" "$nginx_template" "$work_dir/out-1.conf"
expected_hash=$(perl -MDigest::SHA=sha256_base64 -e '
  my $h = sha256_base64("window.__boot = 1;");
  $h .= "=" x ((4 - length($h) % 4) % 4);
  print "sha256-$h";
')
jsonld_hash=$(perl -MDigest::SHA=sha256_base64 -e '
  my $h = sha256_base64("{\"@context\":\"https://schema.org\",\"@type\":\"WebApplication\"}");
  $h .= "=" x ((4 - length($h) % 4) % 4);
  print "sha256-$h";
')
grep -Fq "'$expected_hash'" "$work_dir/out-1.conf"
if grep -Fq "$jsonld_hash" "$work_dir/out-1.conf"; then
  printf 'test-csp-renderer: JSON-LD block must not be hashed into script-src\n' >&2
  exit 1
fi

# 2. HTML with only JSON-LD and no executable inline scripts must fail.
cat >"$work_dir/jsonld-only.html" <<'HTML'
<!doctype html>
<html><head><script type="application/ld+json">{"@type":"WebApplication"}</script></head></html>
HTML
if "$renderer" "$work_dir/jsonld-only.html" "$nginx_template" "$work_dir/out-2.conf" 2>/dev/null; then
  printf 'test-csp-renderer: expected failure when no executable inline script exists\n' >&2
  exit 1
fi

# 3. Config containing unsafe-inline must be rejected.
sed 's/__INLINE_SCRIPT_HASHES__/__INLINE_SCRIPT_HASHES__ '\''unsafe-inline'\''/' \
  "$nginx_template" >"$work_dir/unsafe.conf"
if "$renderer" "$work_dir/with-jsonld.html" "$work_dir/unsafe.conf" "$work_dir/out-3.conf" 2>/dev/null; then
  printf 'test-csp-renderer: expected failure when unsafe-inline is present\n' >&2
  exit 1
fi

# 4. Real frontend index.html renders cleanly against infra/nginx/nginx.conf.
"$renderer" "$repo_root/apps/frontend/index.html" "$nginx_template" "$work_dir/out-real.conf"
grep -Fq "sha256-" "$work_dir/out-real.conf"
if grep -Fq "__INLINE_SCRIPT_HASHES__" "$work_dir/out-real.conf"; then
  printf 'test-csp-renderer: unresolved placeholder in rendered config\n' >&2
  exit 1
fi

printf 'CSP renderer tests passed\n'
