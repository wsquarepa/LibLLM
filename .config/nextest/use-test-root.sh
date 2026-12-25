#!/bin/sh
# Every test that builds an HTTP client loads the root certificates, and parsing the host's few
# hundred takes a debug build tens of milliseconds. No test reaches a server over trusted TLS, so
# one certificate is enough; the TLS verifier refuses an empty store.
set -eu
echo "SSL_CERT_FILE=$PWD/.config/nextest/test-root.pem" >>"$NEXTEST_ENV"
