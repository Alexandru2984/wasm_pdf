#!/bin/sh
set -eu

# Work from the immutable image's generated configuration so all bootstrap
# script hashes and WASM/worker headers are retained.
sed \
    -e '/^    upstream backend_api {/,/^    }/d' \
    -e '/^        location = \/api\/v1\/storage\/objects {/,/^        }/d' \
    -e '/^        location \/api\/ {/,/^        }/c\        location ^~ /api/ {\n            default_type application/json;\n            return 503 '\''{"error":"Accounts and server features are temporarily unavailable"}'\'';\n        }\n        location = /api { return 503; }' \
    -e '/^        location \/health\/ {/,/^        }/c\        location ^~ /health/ { return 503; }\n        location = /health { return 503; }' \
    -e '/listen 8080;/a\        add_header Strict-Transport-Security "max-age=31536000" always;' \
    -e '/location = \/index.html {/a\            alias /tmp/browser-index.html;' \
    -e '/location = \/index.html {/i\        location = /browser-only.css {\n            alias /etc/nginx/browser-only.css;\n            expires -1;\n        }' \
    /etc/nginx/nginx.conf > /tmp/browser-nginx.conf

sed 's|</head>|<link rel="stylesheet" href="/browser-only.css" /></head>|' \
    /usr/share/nginx/html/index.html > /tmp/browser-index.html

exec nginx -c /tmp/browser-nginx.conf -g 'daemon off;'
