#!/bin/sh
# Starts a MariaDB, or a MySQL with MARIADB_IMAGE=mysql:8.4, that takes only encrypted connections, for the tests that need one:
#   sh crates/harbor-server/tests/connect/mariadb.sh
#   cargo test --test connect -- --ignored
# docker rm -f harbor-test-mariadb ends it.
set -eu
image=${MARIADB_IMAGE:-mariadb:11.8}
# Below 32768, because from there on a machine hands out ports by itself and may have given this one away.
port=${HARBOR_TEST_MARIADB_PORT:-23306}
here=${HARBOR_TEST_MARIADB_DIR:-$(cd "$(dirname "$0")/../../../.." && pwd)/target/test-mariadb}
mkdir -p "$here"
# Without this file openssl makes the certificate of an authority, which no server may show.
printf '%s\n' '[req]' 'distinguished_name=name' 'x509_extensions=server' 'prompt=no' '[name]' 'CN=localhost' \
  '[server]' 'basicConstraints=critical,CA:FALSE' 'subjectAltName=DNS:localhost' > "$here/server.cnf"
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -config "$here/server.cnf" -keyout "$here/key.pem" -out "$here/ca.pem" 2>/dev/null
# The server runs as a user of its own and has to read the key of this throwaway certificate.
chmod 644 "$here/key.pem"
docker run -d --name harbor-test-mariadb -p "127.0.0.1:$port:3306" -e MYSQL_ROOT_PASSWORD=harbor -v "$here:/tls:ro" "$image" \
  --ssl-cert=/tls/ca.pem --ssl-key=/tls/key.pem --require-secure-transport=ON >/dev/null
for _ in $(seq 60); do
  # Over the network, because the server that sets itself up first does not listen there.
  for client in "mariadb --skip-ssl-verify-server-cert" mysql; do
    docker exec harbor-test-mariadb $client -h127.0.0.1 -uroot -pharbor -e "SELECT 1" >/dev/null 2>&1 && exit 0
  done
  sleep 1
done
docker logs harbor-test-mariadb
exit 1
