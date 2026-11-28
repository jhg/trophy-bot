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
chmod o-rw "$release_dir/.env"
if command -v setfacl >/dev/null 2>&1 && setfacl -m u:www-data:r-- "$release_dir/.env"; then
  :
elif chgrp www-data "$release_dir/.env"; then
  chmod g+r,g-w "$release_dir/.env"
else
  printf '%s\n' 'Cannot grant www-data read access to dist/.env; install setfacl or run release.sh with permission to change its group.' >&2
  exit 1
fi

rm -rf "$repo_dir/target"
