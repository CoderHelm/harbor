#!/bin/sh
# Only the server gets the moved clock. The shell and the tools that set it up do not need it.
set -e
data=/tmp/data
echo harbor > /tmp/password
initdb -D "$data" -U harbor --pwfile=/tmp/password -A scram-sha-256 > /dev/null
# The functions sign in with a pass that only AWS can check.
echo "hostssl all harbor_app,harbor_owner all trust" >> "$data/pg_hba.conf"
echo "host all all all scram-sha-256" >> "$data/pg_hba.conf"
cp /clock/server.key /clock/server.crt "$data/"
chmod 600 "$data/server.key"
clock=/clock/shift
if [ -n "${PROOF_FOLLOW:-}" ]; then
  clock=/tmp/shift
  cp /clock/shift "$clock"
  chmod 644 "$clock"
  # In one write, so that nobody ever reads half of it.
  while dd if=/clock/shift of="$clock" bs=16 count=1 conv=notrunc 2> /dev/null; do sleep 0.1; done &
fi
exec env LD_PRELOAD=/shift.so PROOF_CLOCK="$clock" \
  postgres -D "$data" -c "listen_addresses=*" -c ssl=on -c fsync=off -c max_connections=300 -c log_lock_waits=on
