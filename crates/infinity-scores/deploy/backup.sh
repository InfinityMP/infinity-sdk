#!/bin/sh
# Run by infinity-scores-backup.service. An old copy goes only once the new one is there.
set -eu
cd "$STATE_DIRECTORY"
mkdir -p backups
at=$(date -u +%Y%m%dT%H%M%SZ)
/usr/local/bin/infinity-scores backup "backups/$at.db" .
cp -p scores.key "backups/$at.key"
find backups -type f -mtime +6 -delete
echo "backups/$at.db, $(ls backups/*.db | wc -l) kept"
