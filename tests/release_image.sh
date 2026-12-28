#!/usr/bin/env bash
# Use local images only, in a disposable Compose project with no source tree.
set -euo pipefail

current=${1:?usage: bash tests/release_image.sh VERSION [PREVIOUS]}
previous=${2:-}
unset PORT DASHBOARD_PORT GITHUB_PRIVATE_KEY_HOST_PATH
dir=$(mktemp -d)
cp docker-compose.yml .env.example "$dir/"
cd "$dir"
project="release-${dir##*.}"
compose() {
  docker compose -f docker-compose.yml -p "${project,,}" "$@"
}
trap 'compose down -v; rm -rf "$dir"' EXIT

cp .env.example .env
openssl genrsa -out github-app.pem 2048 2>/dev/null
# Only the disposable key in this private directory needs to be readable by UID 10001.
chmod 644 github-app.pem
sha256sum .env github-app.pem > config.sha256

check() {
  export FXCK_BOT_VERSION=$1
  compose up --no-build --pull never --force-recreate --wait --wait-timeout 90
  test "$(docker inspect -f '{{.Config.Image}}' "$(compose ps -q bot)")" = "ghcr.io/fxckcode/fxck-bot:$1"
  test "$(curl -fsS http://127.0.0.1:3000/ready)" = ready
  sha256sum --check config.sha256
  test "$(compose exec -T redis redis-cli get release-test)" = preserved
  echo "$1: ready, configuration and Redis OK"
}

export FXCK_BOT_VERSION=${previous:-$current}
compose up -d --wait --wait-timeout 60 redis
compose exec -T redis redis-cli set release-test preserved
if [[ -n $previous ]]; then
  check "$previous"
fi
check "$current"
if [[ -n $previous ]]; then
  check "$previous"
fi
