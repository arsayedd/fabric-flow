#!/usr/bin/env bash
#
# رفع سيرفر صنعة (Rust) على السيرفر وتشغيله.
#
#   SSH_TARGET=root@187.127.79.131 ./deploy/api.sh
#
# بيرفع `server/` لـ`/opt/sanaa/src`، بيبني هناك (`cargo build --release`)،
# بيبدّل الباينري ويعمل restart للخدمة، وبيتأكد إن `/api/health` بيرد.
# المرة الأولى بس: بيعمل الداتا بيز (`sanaa-db`) وملف الإعدادات والخدمة.
# التفاصيل في `docs/api.md`.
#
set -euo pipefail
SSH_TARGET="${SSH_TARGET:?لازم تحدد SSH_TARGET — مثال: SSH_TARGET=root@187.127.79.131}"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
say() { printf "\n\033[1m▸ %s\033[0m\n" "$1"; }

say "التجهيز لأول مرة (لو مش معمول)"
ssh "$SSH_TARGET" 'bash -s' <<'EOF'
set -euo pipefail
mkdir -p /opt/sanaa/{pgdata,backups,src}; chmod 700 /opt/sanaa
command -v cargo >/dev/null || [ -x ~/.cargo/bin/cargo ] || curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
if [ ! -f /opt/sanaa/db.secret ]; then openssl rand -hex 24 > /opt/sanaa/db.secret; chmod 600 /opt/sanaa/db.secret; fi
PW=$(cat /opt/sanaa/db.secret)
if ! docker ps -a --format '{{.Names}}' | grep -qx sanaa-db; then
  docker run -d --name sanaa-db --restart unless-stopped -p 127.0.0.1:5440:5432 \
    -e POSTGRES_USER=sanaa -e POSTGRES_DB=sanaa -e POSTGRES_PASSWORD="$PW" \
    -v /opt/sanaa/pgdata:/var/lib/postgresql/data --memory 384m postgres:17-alpine \
    -c shared_buffers=64MB -c max_connections=30 -c work_mem=4MB -c effective_cache_size=256MB
fi
if [ ! -f /opt/sanaa/api.env ]; then
  printf 'DATABASE_URL=postgres://sanaa:%s@127.0.0.1:5440/sanaa\nBIND=127.0.0.1:8790\nCOOKIE_DOMAIN=.sanaa.cloud\nCOOKIE_SECURE=1\nRUST_LOG=info,tower_http=warn\n' "$PW" > /opt/sanaa/api.env
  chmod 600 /opt/sanaa/api.env
fi
EOF

say "رفع الكود"
rsync -az --delete --exclude target "$HERE/../server/" "$SSH_TARGET:/opt/sanaa/src/"
scp -q "$HERE/sanaa-api.service" "$SSH_TARGET:/etc/systemd/system/sanaa-api.service"
scp -q "$HERE/sanaa-backup.sh" "$SSH_TARGET:/usr/local/bin/sanaa-backup"

say "البناء والتشغيل"
ssh "$SSH_TARGET" 'bash -s' <<'EOF'
set -euo pipefail
source ~/.cargo/env
cd /opt/sanaa/src && nice -n 10 cargo build --release -j 4
install -m 755 target/release/sanaa-api /usr/local/bin/sanaa-api
chmod 755 /usr/local/bin/sanaa-backup
echo '30 3 * * * root /usr/local/bin/sanaa-backup' > /etc/cron.d/sanaa-backup
systemctl daemon-reload
systemctl enable sanaa-api >/dev/null 2>&1
systemctl restart sanaa-api
for i in 1 2 3 4 5 6 7 8 9 10; do
  curl -sf 127.0.0.1:8790/api/health >/dev/null && { echo "  ✓ /api/health"; exit 0; }
  sleep 1
done
echo "✗ الخدمة مابتردش"; journalctl -u sanaa-api -n 30 --no-pager; exit 1
EOF
