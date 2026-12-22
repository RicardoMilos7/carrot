#!/usr/bin/env bash
# The four stores use a single compiled fixture. Containers bind only ephemeral loopback ports;
# failing to reach a configured service is a hard failure, never an implicit skip.
set -euo pipefail
carrot=$(realpath "${1:?pass the Carrot compiler path}")
root=$(git rev-parse --show-toplevel)
work=$(mktemp -d)
containers=()
cleanup() {
  if (( ${#containers[@]} )); then docker rm -f "${containers[@]}" >/dev/null || true; fi
  rm -rf "$work"
}
trap cleanup EXIT
export CARROT_PACKAGES="$root/packages"
export CARROT_HOME="$work/home"
cd "$work"
"$carrot" build "$root/tests/turnip/live_stores.ct" -o "$work/stores"
containers+=("$(docker run -d -p 127.0.0.1::5432 -e POSTGRES_PASSWORD=fixture -e POSTGRES_DB=carrot postgres:16)")
containers+=("$(docker run -d -p 127.0.0.1::3306 -e MYSQL_ROOT_PASSWORD=fixture -e MYSQL_DATABASE=carrot -e MYSQL_USER=carrot -e MYSQL_PASSWORD=fixture mysql:8.4)")
containers+=("$(docker run -d -p 127.0.0.1::6379 redis:7-alpine)")
pg=${containers[0]}; mysql=${containers[1]}; redis=${containers[2]}
# Use TCP (not the temporary Unix socket MySQL uses during initialization).
wait_ready() {
  local end=$((SECONDS + 180))
  until "$@" >/dev/null 2>&1; do
    if (( SECONDS >= end )); then printf 'service did not become ready: %s\n' "$1" >&2; return 1; fi
    sleep 1
  done
}
wait_ready docker exec -e PGPASSWORD=fixture "$pg" psql -h 127.0.0.1 -U postgres -d carrot -c 'SELECT 1'
wait_ready docker exec -e MYSQL_PWD=fixture "$mysql" mysql --protocol=tcp -h 127.0.0.1 -ucarrot carrot -e 'SELECT 1'
wait_ready docker exec "$redis" redis-cli ping
port() { docker port "$1" "$2/tcp" | cut -d: -f2; }
export CARROT_TEST_POSTGRES="postgres://postgres:fixture@127.0.0.1:$(port "$pg" 5432)/carrot?sslmode=disable"
export CARROT_TEST_MYSQL="mysql://carrot:fixture@127.0.0.1:$(port "$mysql" 3306)/carrot"
export CARROT_TEST_REDIS="redis://127.0.0.1:$(port "$redis" 6379)/0"
"$work/stores" | tee "$work/results"
for name in SQLite PostgreSQL MySQL Redis; do grep -qx "PASS $name" "$work/results"; done
