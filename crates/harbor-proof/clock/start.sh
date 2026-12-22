#!/bin/sh
# Only the server gets the moved clock. The shell and the tools that set it up do not need it.
set -e
data=/tmp/data
echo harbor > /tmp/password
initdb -D "$data" -U harbor --pwfile=/tmp/password -A scram-sha-256 > /dev/null
echo "host all all all scram-sha-256" >> "$data/pg_hba.conf"
exec env LD_PRELOAD=/shift.so PROOF_CLOCK=/clock/shift \
  postgres -D "$data" -c "listen_addresses=*" -c fsync=off -c max_connections=300
