#!/usr/bin/env bash
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

# release-plz 0.4.3 assumes every crate existed at the latest shared tag.
# Only during update, give new crates an unmatched tag pattern so they get
# initial-release handling. Tag creation still uses the tracked CLI config.
config=$(mktemp --suffix=.toml)
trap 'rm -f "$config"' EXIT
cp release-plz.toml "$config"
latest=$(git tag --sort=-version:refname --list 'v*' | awk '/^v[0-9]+\.[0-9]+\.[0-9]+$/ && !seen++')
if [[ -n "$latest" ]]; then
  packages=$(cargo metadata --locked --no-deps --format-version 1 |
    jq -r '. as $ws | .packages[] | [.name, (.manifest_path | ltrimstr($ws.workspace_root + "/"))] | @tsv')
  while IFS=$'\t' read -r name manifest; do
    if ! git cat-file -e "$latest:$manifest" 2>/dev/null; then
      printf '\n[[package]]\nname = "%s"\ngit_tag_name = "{{ package }}-v{{ version }}"\n' "$name" >> "$config"
    fi
  done <<< "$packages"
fi

release-plz update --config "$config"
if ! git diff --quiet -- Cargo.toml; then
  for project in web gui fuzz experiments/gc experiments/jit; do
    cargo update --workspace --manifest-path "$project/Cargo.toml"
  done
fi
