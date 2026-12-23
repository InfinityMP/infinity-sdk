#!/bin/bash
# Installs the leaderboards' service on this machine, or updates it. As root, from this folder:
#   ./install.sh <infinity-scores>
# The first time it leaves /etc/infinity-scores to be filled in, and starts nothing. A version that does not come up
# is taken back for the one before it.
set -euo pipefail
cd "$(dirname "$0")"
new=${1:?which program? ./install.sh <infinity-scores>}
etc=/etc/infinity-scores bin=/usr/local/bin/infinity-scores
healthy() { for _ in $(seq 20); do curl -fs --max-time 2 http://127.0.0.1:7320/health && echo && return; sleep 0.5; done; return 1; }

id infinity-scores >/dev/null 2>&1 || useradd --system --home-dir /var/lib/infinity-scores --shell /usr/sbin/nologin infinity-scores
install -d -m 755 $etc /usr/local/lib/infinity-scores
first=
for f in settings boards.toml; do [ -e $etc/$f ] || { install -m 644 $f $etc/$f; first=yes; }; done
"$new" check $etc/boards.toml

[ -e $bin ] && cp -p $bin $bin.before
install -m 755 "$new" $bin.new && mv -f $bin.new $bin
install -m 755 backup.sh /usr/local/lib/infinity-scores/backup.sh
install -m 644 infinity-scores.service infinity-scores-backup.service infinity-scores-backup.timer /etc/systemd/system/
systemctl daemon-reload
if [ -n "$first" ]; then
  echo "Now fill in $etc/settings and $etc/boards.toml, then run this again."
  exit
fi

systemctl enable -q infinity-scores infinity-scores-backup.timer
systemctl start infinity-scores-backup.timer
systemctl restart infinity-scores
healthy && exit
echo "it does not answer:"; journalctl -u infinity-scores -n 8 --no-pager -o cat
if [ -e $bin.before ]; then mv -f $bin.before $bin; systemctl restart infinity-scores; echo "back to the one before:"; healthy; fi
exit 1
