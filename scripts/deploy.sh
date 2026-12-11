#!/usr/bin/env bash
# Usage: deploy.sh TAG [SSH_HOST]   (default root@192.168.1.52)
# Builds lustpress:TAG, loads it on the host, and smoke-tests it in a throwaway
# container on port 3001 beside the live one. Only when every site passes does
# it point /opt/lustpress/compose.yml at TAG (keeping compose.yml.bak-<old tag>)
# and recreate the live container.
set -euo pipefail
TAG=${1:?usage: deploy.sh TAG [SSH_HOST]}
HOST=${2:-root@192.168.1.52}
IMAGE=lustpress:$TAG
CANDIDATE=lustpress-candidate
DIR=/opt/lustpress
cd "$(dirname "$0")/.."

docker build -q -t "$IMAGE" .
docker save "$IMAGE" | gzip -1 | ssh "$HOST" 'gunzip | docker load'

# The candidate takes the live container's environment and CA bundle, minus the
# activity log, so the smoke test neither differs from production nor lands in the log.
ssh "$HOST" bash -s -- "$IMAGE" "$CANDIDATE" <<'EOF'
set -euo pipefail
docker rm -f "$2" >/dev/null 2>&1 || true
docker inspect lustpress --format '{{range .Config.Env}}{{println .}}{{end}}' |
  grep -v -e '^ACTIVITY_LOG=' -e '^$' >/tmp/lustpress-candidate.env
docker run -d --rm --name "$2" -p 127.0.0.1:3001:3000 --read-only --tmpfs /tmp \
  --env-file /tmp/lustpress-candidate.env \
  -v /etc/ssl/certs/ca-certificates.crt:/etc/ssl/certs/ca-certificates.crt:ro \
  "$1" >/dev/null
rm -f /tmp/lustpress-candidate.env
for _ in $(seq 30); do curl -sf -o /dev/null http://localhost:3001/ && exit 0; sleep 1; done
echo "candidate never answered" >&2
docker logs "$2" 2>&1 | tail -20 >&2
exit 1
EOF

status=0
ssh "$HOST" "USER_AGENT=\$(docker inspect $CANDIDATE --format '{{range .Config.Env}}{{println .}}{{end}}' | sed -n 's/^USER_AGENT=//p') bash -s -- http://localhost:3001" \
  <scripts/smoke-web.sh || status=$?
ssh "$HOST" "docker rm -f $CANDIDATE >/dev/null"
if [ "$status" -ne 0 ]; then
  echo "Smoke test failed: $IMAGE not deployed; the live container is unchanged." >&2
  exit 1
fi

ssh "$HOST" bash -s -- "$IMAGE" "$DIR" <<'EOF'
set -euo pipefail
cd "$2"
old=$(sed -n 's/^ *image: *lustpress:\(.*\)$/\1/p' compose.yml)
[ "$old" != "${1#lustpress:}" ] && cp compose.yml "compose.yml.bak-$old"
sed -i "s|^\( *image: *\)lustpress:.*$|\1$1|" compose.yml
docker compose up -d
for _ in $(seq 30); do curl -sf -o /dev/null http://localhost:3000/ && { echo "Deployed $1 (was lustpress:$old)"; exit 0; }; sleep 1; done
echo "live container never answered after the switch; roll back with compose.yml.bak-$old" >&2
exit 1
EOF
