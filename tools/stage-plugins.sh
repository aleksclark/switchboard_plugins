#!/usr/bin/env bash
# CI and release must agree on the exact set of WASM assets, including first releases.
set -euo pipefail
out=${1:?provide a new staging directory}

plugins=()
for toml in plugins/*/Cargo.toml; do
  plugins+=("$(basename "${toml%/*}")")
done

# Do not deduplicate: repeated listings must fail too.
diff -u <(printf '%s\n' "${plugins[@]}" | sort) <(jq -r '.plugins[].name' manifest.json | sort)

mkdir "$out"
for plugin in "${plugins[@]}"; do
  src="target/wasm32-wasip1/release/${plugin}_wasm.wasm"
  if [[ ! -s "$src" ]]; then
    echo "Missing or empty: $src" >&2
    exit 1
  fi
  cp "$src" "$out/$plugin.wasm"
  echo "OK: $plugin.wasm ($(stat -c%s "$src") bytes)"
done
