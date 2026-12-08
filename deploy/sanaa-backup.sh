#!/usr/bin/env bash
# نسخة احتياطية يومية لداتا بيز صنعة — بتحتفظ بآخر ١٤ يوم.
# بتشتغل من /etc/cron.d/sanaa-backup الساعة ٣:٣٠ الصبح.
set -euo pipefail
DIR=/opt/sanaa/backups
mkdir -p "$DIR"
F="$DIR/sanaa-$(date +%Y%m%d-%H%M).sql.gz"
docker exec sanaa-db pg_dump -U sanaa -d sanaa --no-owner | gzip -9 > "$F.tmp"
mv "$F.tmp" "$F"
chmod 600 "$F"
ls -1t "$DIR"/sanaa-*.sql.gz | tail -n +15 | xargs -r rm -f
