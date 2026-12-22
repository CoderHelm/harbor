#!/bin/sh
# Starts a MariaDB that takes only encrypted connections, for the tests that need one:
#   sh crates/harbor-server/tests/connect/mariadb.sh
#   cargo test --test connect -- --ignored
# docker rm -f harbor-test-mariadb ends it.
set -eu
image=${MARIADB_IMAGE:-mariadb:11.8}
port=${HARBOR_TEST_MARIADB_PORT:-53306}
here=${HARBOR_TEST_MARIADB_DIR:-$(cd "$(dirname "$0")/../../../.." && pwd)/target/test-mariadb}
mkdir -p "$here"
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=localhost" -addext "subjectAltName=DNS:localhost" \
  -keyout "$here/key.pem" -out "$here/ca.pem" 2>/dev/null
# The server runs as a user of its own and has to read the key of this throwaway certificate.
chmod 644 "$here/key.pem"
docker run -d --name harbor-test-mariadb -p "127.0.0.1:$port:3306" -e MARIADB_ROOT_PASSWORD=harbor -v "$here:/tls:ro" "$image" \
  --ssl-cert=/tls/ca.pem --ssl-key=/tls/key.pem --require-secure-transport=ON >/dev/null
for _ in $(seq 60); do
  docker exec harbor-test-mariadb healthcheck.sh --connect --innodb_initialized >/dev/null 2>&1 && exit 0
  sleep 1
done
docker logs harbor-test-mariadb
exit 1
