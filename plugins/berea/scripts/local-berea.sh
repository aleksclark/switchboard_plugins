#!/usr/bin/env bash
# Run a real, offline Berea from a local checkout and point the plugin tooling
# at it. Nothing touches a live service, real credentials or library data:
#
#   - the checkout is only read (`git archive <rev>` into a private temp copy);
#   - Berea gets a fresh socket-only PostgreSQL, empty book and object dirs
#     and a random synthetic key that is never printed;
#   - Berea, PostgreSQL and the client run in a private network namespace
#     whose only interface is loopback, so no publisher can be contacted even
#     if a job were queued.
#
# Usage:
#   plugins/berea/scripts/local-berea.sh <berea-checkout> <rev> catalog
#       regenerate plugins/berea/catalog.json from the real full-mode tools/list
#   plugins/berea/scripts/local-berea.sh <berea-checkout> <rev> test
#       run the built berea_wasm.wasm against the CLI and a second isolated
#       queue/reader service using synthetic JATS publisher delivery
#       (build first: RUSTFLAGS='-C link-arg=--allow-undefined'
#        cargo build --target wasm32-wasip1 --release -p berea-wasm)
#
# Requires git, go, python3, PostgreSQL server binaries (initdb, pg_ctl,
# createdb), util-linux unshare with unprivileged user namespaces, and ip.
# The test also exercises Berea's isolated Linux/amd64 HTML/XML readers.
set -euo pipefail

if [[ $# -ne 3 || ! $3 =~ ^(catalog|test)$ ]]; then
    sed -n '2,/^set -euo/p' "$0" | sed '$d' >&2
    exit 2
fi
checkout=$1 rev=$2 action=$3
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)
for tool in git go python3 initdb pg_ctl createdb unshare ip; do
    command -v "$tool" >/dev/null || { echo "missing $tool" >&2; exit 1; }
done

work=$(mktemp -d "${TMPDIR:-/tmp}/berea-local.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir -p "$work/src" "$work/books" "$work/objects" "$work/sock"
chmod 700 "$work/objects"
commit=$(git -C "$checkout" rev-parse --verify "$rev^{commit}")
git -C "$checkout" archive "$commit" | tar -x -C "$work/src"
echo "berea $commit" >&2
(cd "$work/src" && go build -trimpath -o "$work/berea" ./cmd/berea)
if [[ $action == test ]]; then
    test -f "$repo/target/wasm32-wasip1/release/berea_wasm.wasm" || {
        echo "build berea_wasm.wasm first" >&2
        exit 1
    }
    cp "$repo/plugins/berea/scripts/seed-evidence.go" "$work/src/seed-evidence.go"
    go -C "$work/src" build -trimpath -o "$work/seed-evidence" ./seed-evidence.go
    go -C "$repo/tools/wasm-debug" test -c -o "$work/wasm-debug.test" .
    # The CLI above is unmodified. Only the additional test binary gets a
    # synthetic HTTP transport for the worker and a separate database schema.
    cp "$repo/plugins/berea/scripts/testdata/jats_publisher.go" "$work/src/internal/acquire/publicweb/"
    cp "$repo/plugins/berea/scripts/testdata/jats_service_test.go" "$work/src/cmd/berea/"
    go -C "$work/src" test -c -o "$work/jats-service.test" ./cmd/berea
fi

# The rest runs with loopback as the only network interface: an outer user
# namespace brings lo up, an inner one maps back to the invoking user (initdb
# refuses to run as root).
cat >"$work/inner.sh" <<'INNER'
set -euo pipefail
key=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')
addr=127.0.0.1:18780
dsn="host=$WORK/sock user=berea dbname=berea sslmode=disable"
initdb -D "$WORK/data" --username=berea --auth-local=trust --auth-host=reject --no-locale --encoding=UTF8 >/dev/null
pg_ctl -D "$WORK/data" -o "-c listen_addresses='' -c unix_socket_directories=$WORK/sock" -w -l "$WORK/pg.log" start >/dev/null
stop() {
    if [[ -n ${server:-} ]]; then kill "$server" 2>/dev/null || true; wait "$server" 2>/dev/null || true; fi
    pg_ctl -D "$WORK/data" -m fast -w stop >/dev/null || true
}
trap stop EXIT
createdb -h "$WORK/sock" -U berea berea
cd "$WORK"
BEREA_DATABASE_URL="$dsn" BEREA_ROOT_ID=local BEREA_MOUNT="$WORK/books" "$WORK/berea" migrate
if [[ $ACTION == test ]]; then
    revision=$("$WORK/seed-evidence")
fi
# Pass the synthetic key through the environment, not env(1)'s argv.
BEREA_KEY="$key" BEREA_ADDR="$addr" BEREA_DATABASE_URL="$dsn" BEREA_DOWNLOAD_ORIGIN="http://$addr" \
    BEREA_ROOT_ID=local BEREA_MOUNT="$WORK/books" BEREA_OBJECTS="$WORK/objects" BEREA_WEB_PROFILE=tn \
    "$WORK/berea" serve >"$WORK/serve.log" 2>&1 &
server=$!
for _ in $(seq 100); do
    grep -q listening "$WORK/serve.log" && break
    kill -0 "$server" 2>/dev/null || { cat "$WORK/serve.log" >&2; exit 1; }
    sleep 0.1
done
case $ACTION in
catalog)
    BEREA_URL="http://$addr" BEREA_KEY="$key" "$PYTHON" "$REPO/plugins/berea/scripts/update-catalog.py" ;;
test)
    cd "$REPO/tools/wasm-debug"
    BEREA_LOCAL_URL="http://$addr" BEREA_LOCAL_KEY="$key" BEREA_LOCAL_REVISION="$revision" \
        "$WORK/wasm-debug.test" -test.run '^TestBereaWASMLocalBerea$' -test.count=1 -test.v
    cd "$WORK"
    TMPDIR="$WORK" BEREA_TEST_DATABASE_URL="$dsn" \
        "$WORK/jats-service.test" -test.run '^TestSwitchboardJATS$' -test.count=1 -test.v ;;
esac
INNER
# Resolve version-manager shims before clearing the environment and changing HOME.
python=$(python3 -c 'import sys; print(sys.executable)')
env -i PATH="$PATH" HOME="$work" WORK="$work" REPO="$repo" ACTION="$action" PYTHON="$python" \
    unshare --user --map-root-user --net bash -c \
    'ip link set lo up && unshare --user --map-user="$1" --map-group="$2" bash "$WORK/inner.sh"' \
    _ "$(id -u)" "$(id -g)"
