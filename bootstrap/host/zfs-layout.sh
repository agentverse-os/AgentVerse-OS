#!/usr/bin/env bash
# ZFS layout (the datasets are fixed at install, the snapshot policy is a setting).
#
# Usage:
#   DISKS="/dev/disk/by-id/nvme-A /dev/disk/by-id/nvme-B" sudo ./zfs-layout.sh create   # create the pool (a mirror of two disks)
#   DISKS="/dev/disk/by-id/nvme-A"                        sudo ./zfs-layout.sh create   # one disk, no mirror
#   sudo ./zfs-layout.sh datasets                                                      # only the datasets on the existing tank pool
#   sudo ./zfs-layout.sh verify                                                        # check
#
# Does nothing to a disk without an explicit DISKS and the create subcommand. The script is
# idempotent for datasets.
set -euo pipefail
# the texts in the language of the terminal (bootstrap/i18n.sh)
. "$(cd "$(dirname "$0")/.." && pwd)/i18n.sh"

POOL="${POOL:-tank}"
ARC_MAX_GB="${ARC_MAX_GB:-6}"

need() { command -v "$1" >/dev/null 2>&1 || { echo "$(T 'no such command: %s (apt install zfsutils-linux)' "$1")"; exit 1; }; }
need zpool; need zfs

create_pool() {
  [[ -n "${DISKS:-}" ]] || { echo "$(T 'DISKS is not set — no disk is touched')"; exit 1; }
  if zpool list "$POOL" >/dev/null 2>&1; then echo "$(T 'the pool %s already exists, create is skipped' "$POOL")"; return; fi
  read -r -a arr <<< "$DISKS"
  local vdev=("${arr[@]}")
  if (( ${#arr[@]} >= 2 )); then vdev=(mirror "${arr[@]}"); fi
  echo "$(T 'making the pool %s: %s' "$POOL" "${vdev[*]}")"
  zpool create -f \
    -o ashift=12 -o autotrim=on \
    -O compression=zstd -O atime=off -O xattr=sa -O acltype=posixacl -O dnodesize=auto \
    -O normalization=formD -O mountpoint=none \
    "$POOL" "${vdev[@]}"
}

ds() { # ds <name> <mountpoint|none> [zfs props...]
  local name="$1" mp="$2"; shift 2
  if ! zfs list "$POOL/$name" >/dev/null 2>&1; then
    zfs create -o mountpoint="$mp" "$@" "$POOL/$name"
    echo "$(T 'made %s/%s → %s' "$POOL" "$name" "$mp")"
  else
    # change the mountpoint only on a mismatch: zfs set tries to remount a busy dataset (cloudd, docker)
    [[ "$(zfs get -H -o value mountpoint "$POOL/$name")" == "$mp" ]] || zfs set mountpoint="$mp" "$POOL/$name"
    for p in "$@"; do [[ "$p" == "-o" ]] && continue; zfs set "$p" "$POOL/$name"; done
    echo "$(T '%s/%s is there (its properties are checked)' "$POOL" "$name")"
  fi
}

create_datasets() {
  # tank/core — cloudd state, the secret store, the manifest repository; small, backed up first
  ds core        /var/lib/cloudos    -o recordsize=128K
  # tank/postgres — PostgreSQL for Coder and cloudd; 16K for Postgres pages
  ds postgres    /srv/postgres       -o recordsize=16K -o logbias=throughput
  # tank/apps — Store app data, a child dataset per app (bind mount, not a named volume)
  ds apps        /srv/apps           -o recordsize=128K
  # tank/workspaces — the Incus storage pool; no mountpoint needed, Incus manages
  # it itself
  ds workspaces  none
  # tank/docker — the Docker data-root: images and overlay, disposable; snapshots off
  ds docker      /var/lib/docker     -o recordsize=128K -o com.sun:auto-snapshot=false
  # tank/backups — the local restic repository; separate from the
  # data
  ds backups     /srv/backups        -o recordsize=1M   -o com.sun:auto-snapshot=false

  # Example of an app child dataset (cloudd will do this at install):
  #   zfs create tank/apps/whoami   → /srv/apps/whoami

  # ARC limit (memory for the ZFS cache), applied at once and after a
  # reboot
  local bytes=$(( ARC_MAX_GB * 1024 * 1024 * 1024 ))
  echo "options zfs zfs_arc_max=${bytes}" > /etc/modprobe.d/zfs-arc.conf
  echo "$bytes" > /sys/module/zfs/parameters/zfs_arc_max || true
  echo "zfs_arc_max=${ARC_MAX_GB}G"
  # Dirty-data limit: the ZFS default is 10% of RAM, which on a 20 GB host is above a 2 GB ARC — under heavy writes the
  # whole cache fills with data waiting to be written and the txg pipeline stalls (a live server hung this way). A
  # quarter of the ARC, but not less than 256 MiB; applied at once and after a reboot.
  local dirty=$(( bytes / 4 )); (( dirty < 268435456 )) && dirty=268435456
  echo "options zfs zfs_dirty_data_max=${dirty}" >> /etc/modprobe.d/zfs-arc.conf
  echo "$dirty" > /sys/module/zfs/parameters/zfs_dirty_data_max || true
  echo "zfs_dirty_data_max=$(( dirty / 1024 / 1024 ))M"
}

verify() {
  echo "$(T '== pool')"; zpool status "$POOL" | sed -n '1,20p'
  echo "== datasets"; zfs list -o name,used,avail,mountpoint,recordsize,compression -r "$POOL"
  echo "== ARC max: $(( $(cat /sys/module/zfs/parameters/zfs_arc_max) / 1024 / 1024 / 1024 )) G"
  local arc dirty; arc="$(cat /sys/module/zfs/parameters/zfs_arc_max)"; dirty="$(cat /sys/module/zfs/parameters/zfs_dirty_data_max)"
  (( dirty * 2 <= arc )) && echo "$(T 'PASS dirty data max %s M (no more than half of the ARC)' "$(( dirty / 1024 / 1024 ))")" || echo "$(T 'FAIL dirty data max %s M is over half of the ARC — ZFS writes may stall' "$(( dirty / 1024 / 1024 ))")"
  for d in core postgres apps workspaces docker backups; do
    zfs list "$POOL/$d" >/dev/null 2>&1 && echo "PASS dataset $POOL/$d" || echo "FAIL dataset $POOL/$d"
  done
  echo "$(T 'the Incus pool on %s/workspaces is made by install-host.sh: incus storage create default zfs source=%s/workspaces' "$POOL" "$POOL")"
}

case "${1:-}" in
  create)   create_pool; create_datasets; verify ;;
  datasets) create_datasets; verify ;;
  verify)   verify ;;
  *) echo "usage: $0 {create|datasets|verify}"; exit 1 ;;
esac
