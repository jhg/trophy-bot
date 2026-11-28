#!/bin/sh
set -eu

repo_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cd "$repo_dir"

RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C target-cpu=native" \
  cargo build --release --target-dir "$repo_dir/target"

release_dir="$repo_dir/dist"
mkdir -p "$release_dir/images" "$release_dir/logs"
chmod -R o+rwX "$release_dir/images" "$release_dir/logs"
mv "$repo_dir/target/release/trophy-bot" "$release_dir/trophy-bot"
cp "$repo_dir/supervisord.conf" "$release_dir/supervisord.conf"

if [ ! -e "$release_dir/.env" ]; then
  cp "$repo_dir/.env.example" "$release_dir/.env"
fi
if ! chgrp www-data "$release_dir/.env"; then
  printf '%s\n' 'Cannot set dist/.env group to www-data; run release.sh with permission to change its group.' >&2
  exit 1
fi
chmod g+r,g-w,o-rw "$release_dir/.env"

rm -rf "$repo_dir/target"
