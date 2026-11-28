#!/bin/sh
set -eu

if [ "$(id -u)" -ne 0 ]; then
  printf '%s\n' 'Run release.sh as root on the VPS to assign dist/ to www-data.' >&2
  exit 1
fi
if ! id www-data >/dev/null 2>&1; then
  printf '%s\n' 'The www-data user is required on the VPS.' >&2
  exit 1
fi

repo_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cd "$repo_dir"

RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C target-cpu=native" \
  cargo build --release --target-dir "$repo_dir/target"

release_dir="$repo_dir/dist"
mkdir -p "$release_dir/images" "$release_dir/logs"
mv "$repo_dir/target/release/trophy-bot" "$release_dir/trophy-bot"
cp "$repo_dir/supervisord.conf" "$release_dir/supervisord.conf"

if [ ! -e "$release_dir/.env" ]; then
  cp "$repo_dir/.env.example" "$release_dir/.env"
fi
chown -R www-data:www-data "$release_dir"
chmod -R o-rwx "$release_dir"
chmod -R u+rwX "$release_dir/images" "$release_dir/logs"
chmod 550 "$release_dir" "$release_dir/trophy-bot"
chmod 440 "$release_dir/.env" "$release_dir/supervisord.conf"

rm -rf "$repo_dir/target"
