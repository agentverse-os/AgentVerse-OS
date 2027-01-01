#!/usr/bin/env bash
# AgentVerse OS · installation on a clean Ubuntu with one command. Idempotent: a repeated run breaks nothing, any step can
# be called separately. Order: preflight → zfs → host (Docker, Incus, firewall) → tailscale (a link and QR for
# authorization, waiting for confirmation, MagicDNS and HTTPS Certificates) → coder → komodo → edge → cloudd → catalog →
# template → verify.
#
#   sudo bootstrap/install.sh                                    # everything; then — Desktop in the browser
#   sudo bootstrap/install.sh <step>                             # preflight | zfs | host | tailscale | coder | komodo | edge | cloudd | catalog | template | verify
#   sudo DISKS="/dev/disk/by-id/…" bootstrap/install.sh          # create the ZFS pool on these disks (otherwise no pool is created, Incus on dir)
#   sudo PACKAGE=agentverse-os-0.2.0-x86_64.tar.gz bootstrap/install.sh   # the core from an update package (a file or an https URL); it is also the source of bootstrap/ and the template
#   sudo bootstrap/install.sh --help
#
# Variables:
#   EDGE_HOST            the core name; by default the Tailscale node's MagicDNS name (when the node is authorized and MagicDNS and HTTPS are on),
#                        otherwise the one already written in /etc/cloudos/cloudd.env, otherwise the host IPv4 (temporarily, the internal CA)
#   DISKS                disks for the tank pool (space-separated); DISKS_FORCE=1 — do not ask for confirmation (the data on the disks will be destroyed)
#   PACKAGE              the agentverse-os-<version>-<arch>.tar.gz package (a file or an https URL); PACKAGE_SHA256 — the expected sha256 of the file
#   CLOUDD_BIN           a built binary if there is no package (by default ../cloudd/target/release/cloudd or ../cloudd next to bootstrap/)
#   TAILSCALE_AUTH_KEY   authorize the node with a key (or TAILSCALE_AUTH_KEY_FILE — the path to a file with the key; the key does not get into ps and the log)
#   TAILSCALE_HOSTNAME   the node name in the tailnet (by default the machine hostname); set via tailscale set after sign-in
#   TAILSCALE_WAIT       how long to wait for authorization and enabling MagicDNS/HTTPS: Ns | Nm | Nh (default 15m; 0 — do not wait)
#   NONINTERACTIVE=1     do not wait and do not ask (the same without a terminal); ADMIN_EMAIL, ADMIN_PASSWORD (or ADMIN_PASSWORD_FILE) — the Coder/Komodo administrator
#   IMPORT_CATALOG=1     import the upstream catalog (Runtipi, Coolify, Umbrel) even if the manifests already exist
#   ARC_MAX_GB           the ZFS ARC limit (2 for 14 GB RAM, 6 for 64 GB); LOG — the log (default /var/log/agentverse-install.log, 0600)
# Secrets (the admin password, the Coder token, the Komodo key) are generated once and live in /etc/cloudos/cloudd.env (0600); they never get into git.
set -Eeuo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/.." && pwd)"
STATE=/var/lib/cloudos
ENV_FILE=/etc/cloudos/cloudd.env
KOMODO_DIR=/srv/apps/komodo
LOG="${LOG:-/var/log/agentverse-install.log}"
ADMIN_EMAIL_EXPLICIT="${ADMIN_EMAIL:-}"
ADMIN_EMAIL="${ADMIN_EMAIL:-admin@cloudos.local}"
ADMIN_PASSWORD="${ADMIN_PASSWORD:-}"
[[ -z "$ADMIN_PASSWORD" && -n "${ADMIN_PASSWORD_FILE:-}" && -r "${ADMIN_PASSWORD_FILE:-}" ]] && ADMIN_PASSWORD="$(tr -d '\r\n' < "$ADMIN_PASSWORD_FILE")"
ARC_MAX_GB="${ARC_MAX_GB:-2}"
CLOUDD_BIN="${CLOUDD_BIN:-}"
PACKAGE="${PACKAGE:-}"
TAILSCALE_WAIT="${TAILSCALE_WAIT:-15m}"
TAILSCALE_HOSTNAME="${TAILSCALE_HOSTNAME:-}"
TS_ADMIN_DNS="https://login.tailscale.com/admin/dns"
TS_ADMIN_MACHINES="https://login.tailscale.com/admin/machines"
EDGE_HOST_EXPLICIT="${EDGE_HOST:-}"
EDGE_HOST="${EDGE_HOST:-}"
EDGE_RESOLVED=0
TLS_INTERNAL=true
PKG_DIR=""
TEE_PID=""
STEP=""
TTY=0; [[ -z "${NONINTERACTIVE:-}" && -t 0 && -t 1 ]] && TTY=1   # before exec > >(tee): after it stdout is a pipe

# ------------------------------------------------------------------------------------------------------------ helpers
# `log`, `ok`, `warn`, `die`, `confirm` take a text in English and what is put into it (%s): said in the language of the terminal (i18n.sh)
. "$HERE/i18n.sh"
c_bold=$'\033[1m'; c_ok=$'\033[32m'; c_warn=$'\033[33m'; c_err=$'\033[31m'; c_off=$'\033[0m'
log()  { printf '\n%s== %s%s\n' "$c_bold" "$(T "$@")" "$c_off"; }
ok()   { printf '%s✓%s %s\n' "$c_ok" "$c_off" "$(T "$@")"; }
warn() { printf '%s! %s%s\n' "$c_warn" "$(T "$@")" "$c_off"; }
die()  { printf '%s✗ %s%s\n' "$c_err" "$(T "$@")" "$c_off" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
need_root() { [[ $EUID -eq 0 ]] || die 'run it with sudo'; }
rand() { openssl rand -hex "${1:-16}"; }
interactive() { [[ "$TTY" == 1 ]]; }
usage() { sed -n '2,/^set /{/^set /!p}' "$0" | sed 's/^# \{0,1\}//'; }
# a duration Ns | Nm | Nh | N (seconds) → seconds; otherwise an
# error
to_secs() {
  local v="${1:-0}"
  [[ "$v" =~ ^[0-9]+[smh]?$ ]] || die 'TAILSCALE_WAIT="%s": expected 15m, 90s, 2h or 0' "$v"
  case "$v" in *h) echo $(( ${v%h} * 3600 )) ;; *m) echo $(( ${v%m} * 60 )) ;; *s) echo "${v%s}" ;; *) echo "$v" ;; esac
}
human_dur() { # seconds → "15 min" / "2 h" / "90 s"
  local s="$1"
  if (( s >= 3600 && s % 3600 == 0 )); then echo "$(T '%s h' "$((s / 3600))")"; elif (( s >= 60 && s % 60 == 0 )); then echo "$(T '%s min' "$((s / 60))")"; else echo "$(T '%s s' "$s")"; fi
}
env_get() { grep -E "^$1=" "$2" 2>/dev/null | tail -n 1 | cut -d= -f2- || true; }   # the later line wins, as for systemd
env_set() { # env_set FILE KEY VALUE — replace the KEY= line in place or append; no sed, special characters in the value are safe
  local f="$1" k="$2" v="$3" tmp
  mkdir -p "$(dirname "$f")"; [[ -f "$f" ]] || { : > "$f"; chmod 0600 "$f"; }
  tmp="$(mktemp "$f.XXXXXX")"
  K="$k" V="$v" awk 'index($0, ENVIRON["K"] "=") == 1 { if (!done) { print ENVIRON["K"] "=" ENVIRON["V"]; done = 1 }; next } { print } END { if (!done) print ENVIRON["K"] "=" ENVIRON["V"] }' "$f" > "$tmp"
  chmod 0600 "$tmp"; mv -f "$tmp" "$f"
}
lan_ip() { ip -4 route get 1.1.1.1 2>/dev/null | awk '{for (i = 1; i <= NF; i++) if ($i == "src") { print $(i + 1); exit }}' || true; }
is_ipv4() { [[ "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ ]]; }
wait_for() { # wait_for <sec> <description> <command…> — wait for the command to succeed
  local secs="$1" what="$2"; shift 2
  local end=$(( $(date +%s) + secs ))
  while ! "$@" >/dev/null 2>&1; do
    if (( $(date +%s) >= end )); then warn 'did not come in time: %s' "$what"; return 1; fi
    sleep 2
  done
}
confirm() { # confirm <question> — yes without asking only explicitly (NONINTERACTIVE does not count as consent)
  if ! interactive; then return 1; fi
  local a=""; read -r -p "$(T "$@") [y/N] " a </dev/tty; [[ "$a" == [yY] ]]
}
coder_cli() { # the coder CLI as root: the session is the cloudd token from the env file, if it already exists
  local tok; tok="$(env_get CLOUDD_CODER_TOKEN "$ENV_FILE")"
  if [[ -n "$tok" ]]; then CODER_URL=http://127.0.0.1:7080 CODER_SESSION_TOKEN="$tok" coder "$@" </dev/null; else coder "$@" </dev/null; fi
}
admin_password() { # set explicitly — kept; otherwise generated once and lives in cloudd.env
  local p
  if [[ -n "$ADMIN_PASSWORD" ]]; then
    [[ "$(env_get CLOUDOS_ADMIN_PASSWORD "$ENV_FILE")" == "$ADMIN_PASSWORD" ]] || env_set "$ENV_FILE" CLOUDOS_ADMIN_PASSWORD "$ADMIN_PASSWORD"
    echo "$ADMIN_PASSWORD"; return
  fi
  p="$(env_get CLOUDOS_ADMIN_PASSWORD "$ENV_FILE")"
  if [[ -z "$p" ]]; then p="$(rand 12)"; env_set "$ENV_FILE" CLOUDOS_ADMIN_PASSWORD "$p"; fi
  echo "$p"
}
on_error() {
  local rc=$?
  printf "$(F '\n%s✗ step "%s" failed (code %s). Log: %s.%s\n')" "$c_err" "${STEP:-?}" "$rc" "$LOG" "$c_off" >&2
  printf "$(F '%s  Once it is fixed, repeat the step: sudo %s %s — then the rest: sudo %s (every step can be repeated).%s\n')" "$c_err" "$0" "${STEP:-}" "$0" "$c_off" >&2
}
on_exit() { [[ -n "$PKG_DIR" ]] && rm -rf "$PKG_DIR"; if [[ -n "$TEE_PID" ]]; then exec >&- 2>&-; wait "$TEE_PID" 2>/dev/null || true; fi; }
trap on_error ERR
trap on_exit EXIT

# ---------------------------------------------------------------------------------------------------------- tailscale
ts_json()     { local out; out="$(tailscale status --json 2>/dev/null || true)"; if [[ "$out" == \{* ]]; then printf '%s\n' "$out"; else echo '{}'; fi; }
ts_state()    { ts_json | jq -r '.BackendState // "NoState"'; }
ts_dnsname()  { ts_json | jq -r '.Self.DNSName // empty' | sed 's/\.$//'; }
ts_authurl()  { ts_json | jq -r '.AuthURL // empty'; }
ts_magicdns() { ts_json | jq -r '.CurrentTailnet.MagicDNSEnabled // false'; }
ts_https()    { ts_json | jq -r 'if (.CertDomains // []) | length > 0 then "true" else "false" end'; }
ts_ipv4()     { ts_json | jq -r '(.Self.TailscaleIPs // [])[]' | grep -m1 '\.' || true; }
ts_control_reachable() { curl -fsS -m 8 -o /dev/null https://controlplane.tailscale.com/ 2>/dev/null || curl -fsS -m 8 -o /dev/null https://login.tailscale.com/ 2>/dev/null; }
# after sign-in: the node name and accepting DNS from the admin console — via tailscale set (does not require
# listing all flags, unlike up)
ts_apply_prefs() {
  tailscale set --accept-dns=true 2>/dev/null || true
  if [[ -n "$TAILSCALE_HOSTNAME" ]]; then tailscale set --hostname="$TAILSCALE_HOSTNAME" 2>/dev/null || warn 'could not set the node name %s (tailscale set --hostname)' "$TAILSCALE_HOSTNAME"; sleep 2; fi
}
ts_report_state() { # what to do in the node's current state if it is not Running
  case "$(ts_state)" in
    NeedsMachineAuth) warn 'the node is in the tailnet and waits for an administrator: %s (Machines → Needs approval → Approve). Once approved, the connection comes up by itself; then run sudo %s tailscale' "$TS_ADMIN_MACHINES" "$0" ;;
    NeedsLogin) local url; url="$(ts_authurl)"
      if [[ -n "$url" ]]; then warn 'the node is not authorized. Open the link and confirm the node (the link works once; the first-run wizard or sudo %s tailscale gives a new one): %s' "$0" "$url"
      else warn 'the node is not authorized (tailscale status: NeedsLogin). Authorize it later in the first-run wizard in the browser or with sudo %s tailscale' "$0"; fi ;;
    *) warn 'Tailscale is not connected (state %s). The installation goes on by IP; later — sudo %s tailscale or the first-run wizard' "$(ts_state)" "$0" ;;
  esac
}

# Node authorization. `tailscale up` without user flags (otherwise on a node with settings it demands listing them all):
# prints a link and a QR and waits until the node becomes Running (or until --timeout). Without a terminal — only get the
# link.
ts_authorize() {
  local wait_s; wait_s="$(to_secs "$TAILSCALE_WAIT")"
  local key="${TAILSCALE_AUTH_KEY:-}"
  [[ -z "$key" && -n "${TAILSCALE_AUTH_KEY_FILE:-}" && -r "${TAILSCALE_AUTH_KEY_FILE:-}" ]] && key="file:$TAILSCALE_AUTH_KEY_FILE"
  if [[ -n "$key" && "$(ts_state)" != Running ]]; then
    log 'Tailscale: authorization with a key'
    if tailscale up --auth-key="$key" --timeout 2m; then ok 'the node is authorized with the key'; else warn 'tailscale up with the key failed — the usual authorization by link follows'; fi
  fi
  if [[ "$(ts_state)" == Stopped ]]; then   # already signed in but turned off: a "plain up" without flags
    if timeout 70 tailscale up --timeout 60s; then ok 'Tailscale is on'; fi
  fi
  case "$(ts_state)" in Running) ts_apply_prefs; return 0 ;; NeedsMachineAuth) ts_report_state; return 1 ;; esac
  if ! ts_control_reachable; then
    warn 'controlplane.tailscale.com is unreachable — no authorization now (no internet, or outgoing HTTPS is closed). Going on without Tailscale.'
    return 1
  fi
  if interactive && (( wait_s > 0 )); then
    printf "$(F '\n%sThe server has to be added to your Tailscale network.%s\n')" "$c_bold" "$c_off"
    printf "$(F '  1. Open the link below (or scan the QR code with a phone) and sign in to your Tailscale account.\n')"
    printf "$(F '  2. Confirm that the node is added. If the tailnet asks for device approval, approve it: %s\n')" "$TS_ADMIN_MACHINES"
    printf "$(F 'Waiting up to %s. If that is not enough, the installation goes on without Tailscale (Desktop by IP, a certificate of the internal CA),\nand it can be connected later in the first-run wizard in the browser. Not to wait at all: TAILSCALE_WAIT=0.\n\n')" "$(human_dur "$wait_s")"
    if tailscale up --qr --timeout "${wait_s}s"; then
      ts_apply_prefs
      ok 'the node is authorized: %s (%s)' "$(ts_dnsname)" "$(ts_ipv4)"
      return 0
    fi
    if [[ "$(ts_state)" == NeedsMachineAuth ]]; then ts_report_state; return 1; fi
    warn 'the authorization was not finished in %s. The installation goes on without Tailscale: Desktop opens by the local IP (the browser warns about the certificate).' "$(human_dur "$wait_s")"
    warn 'To connect Tailscale later: the first-run wizard in the browser or sudo %s tailscale (the step moves the core and Coder to the node name by itself).' "$0"
    return 1
  fi
  # without a terminal (or TAILSCALE_WAIT=0): start the sign-in (it keeps waiting in tailscaled), take the link from status and
  # continue
  timeout 10 tailscale up --timeout 6s >/dev/null 2>&1 || true
  ts_report_state
  return 1
}

# MagicDNS and HTTPS Certificates are tailnet settings in the admin console; without them the name does not resolve on devices and
# no certificate is issued.
ts_wait_dns_https() {
  local wait_s; wait_s="$(to_secs "$TAILSCALE_WAIT")"; interactive || wait_s=0
  local end=$(( $(date +%s) + wait_s )) shown=0 magic https
  while :; do
    magic="$(ts_magicdns)"; https="$(ts_https)"
    if [[ "$magic" == true && "$https" == true ]]; then ok 'MagicDNS and HTTPS Certificates are on: the name %s, a Let'\''s Encrypt certificate through tailscaled' "$(ts_dnsname)"; return 0; fi
    if (( shown == 0 )); then
      shown=1
      printf "$(F '\n%sFor a name with a Let’s Encrypt certificate the tailnet needs these switched on:%s')" "$c_bold" "$c_off"
      [[ "$magic" == true ]] || printf "$(F ' MagicDNS (devices find the server by name);')"
      [[ "$https" == true ]] || printf "$(F ' HTTPS Certificates (a certificate for %s);')" "$(ts_dnsname)"
      printf "$(F '\n  open %s → DNS: "MagicDNS" → Enable, "HTTPS Certificates" → Enable HTTPS.\n')" "$TS_ADMIN_DNS"
      if (( wait_s > 0 )); then printf "$(F '  Waiting up to %s, checking every 5 s. If both are on and the status has not changed for over a minute:\n  sudo systemctl restart tailscaled (the tunnel breaks for a few seconds), then repeat sudo %s tailscale.\n')" "$(human_dur "$wait_s")" "$0"; fi
    fi
    if (( $(date +%s) >= end )); then
      warn 'MagicDNS and/or HTTPS Certificates are off — for now the core answers by IP with the internal CA. Once they are on, run sudo %s tailscale (or press "Switch the core to %s" in the first-run wizard).' "$0" "$(ts_dnsname)"
      return 1
    fi
    sleep 5
  done
}

# The core name — once per run: an explicit EDGE_HOST → its own name from cloudd.env (not an IP and not a stale *.ts.net) →
# the Tailscale name (Running, MagicDNS and HTTPS on) → the already written IP → the host IPv4. We move from an IP to a
# name by ourselves, away from our own name — never.
resolve_edge_host() {
  if (( EDGE_RESOLVED )); then return 0; fi
  local existing tsname=""
  existing="$(env_get CLOUDD_EDGE_HOST "$ENV_FILE")"
  if [[ "$(ts_state)" == Running && "$(ts_magicdns)" == true && "$(ts_https)" == true ]]; then tsname="$(ts_dnsname)"; fi
  if [[ -n "$EDGE_HOST_EXPLICIT" ]]; then EDGE_HOST="$EDGE_HOST_EXPLICIT"
  elif [[ -n "$existing" && "$existing" == *.ts.net && -n "$tsname" && "$tsname" != "$existing" ]]; then
    EDGE_HOST="$tsname"; warn 'the Tailscale node was renamed: %s → %s — the core moves to the new name' "$existing" "$tsname"
  elif [[ -n "$existing" ]] && ! is_ipv4 "$existing"; then
    EDGE_HOST="$existing"
    if [[ -n "$tsname" && "$tsname" != "$existing" ]]; then warn 'the Tailscale node name %s differs from the core'\''s own name %s — keeping the former (to change: EDGE_HOST=%s sudo %s cloudd coder)' "$tsname" "$existing" "$tsname" "$0"; fi
  elif [[ -n "$tsname" ]]; then EDGE_HOST="$tsname"
  elif [[ -n "$existing" ]]; then EDGE_HOST="$existing"
  else EDGE_HOST="$(lan_ip)"; fi
  [[ -n "$EDGE_HOST" ]] || die 'could not find out the address of the host — set EDGE_HOST'
  if [[ "$EDGE_HOST" == *.ts.net ]]; then TLS_INTERNAL=false; else TLS_INTERNAL=true; fi
  EDGE_RESOLVED=1
}

# Write the core name into cloudd.env: EDGE_HOST, TLS_INTERNAL, fallback entries by IP (merged with the already
# written ones).
write_edge_env() {
  resolve_edge_host
  env_set "$ENV_FILE" CLOUDD_EDGE_HOST "$EDGE_HOST"
  env_set "$ENV_FILE" CLOUDD_TLS_INTERNAL "$TLS_INTERNAL"
  local alt=() h lan ts; lan="$(lan_ip)"; ts="$(ts_ipv4)"
  IFS=',' read -r -a alt <<< "$(env_get CLOUDD_EDGE_ALT_HOSTS "$ENV_FILE")"
  for h in "$lan" "$ts"; do
    [[ -n "$h" ]] || continue
    local dup=0 x; for x in "${alt[@]}"; do [[ "$x" == "$h" ]] && dup=1; done
    (( dup )) || alt+=("$h")
  done
  local out=(); for h in "${alt[@]}"; do [[ -n "$h" && "$h" != "$EDGE_HOST" ]] && out+=("$h"); done
  env_set "$ENV_FILE" CLOUDD_EDGE_ALT_HOSTS "$(IFS=,; echo "${out[*]}")"
}

# Update package (PACKAGE): download, unpack into a temporary directory, check the binary sha256 against manifest.json (and the file
# against PACKAGE_SHA256).
resolve_package() {
  [[ -n "$PACKAGE" && -z "$PKG_DIR" ]] || return 0
  local src="$PACKAGE"
  mkdir -p "$STATE/updates"
  PKG_DIR="$(mktemp -d "$STATE/updates/install.XXXXXX")"
  if [[ "$src" =~ ^https:// ]]; then curl -fsSL "$src" -o "$PKG_DIR/pkg.tar.gz" || die 'could not download %s' "$src"; src="$PKG_DIR/pkg.tar.gz"
  elif [[ "$src" =~ ^http:// ]]; then die 'a package over http:// is not taken (one swapped on the way gets root on the server) — use https:// or a file'; fi
  [[ -f "$src" ]] || die 'package %s not found' "$src"
  if [[ -n "${PACKAGE_SHA256:-}" ]]; then
    local got; got="$(sha256sum "$src" | cut -d' ' -f1)"
    [[ "$got" == "${PACKAGE_SHA256,,}" ]] || die 'the sha256 of the package is not PACKAGE_SHA256'
  fi
  tar -xzf "$src" -C "$PKG_DIR" || die 'the package does not unpack (a tar.gz of scripts/release.sh is needed)'
  [[ -f "$PKG_DIR/manifest.json" && -f "$PKG_DIR/cloudd" ]] || die 'there is no manifest.json or cloudd in the package'
  local want got; want="$(jq -r .cloudd_sha256 "$PKG_DIR/manifest.json")"; got="$(sha256sum "$PKG_DIR/cloudd" | cut -d' ' -f1)"
  [[ "$want" == "$got" ]] || die 'the package is damaged: the sha256 of the binary is not that of manifest.json'
  local arch; arch="$(jq -r '.arch // empty' "$PKG_DIR/manifest.json")"
  [[ -z "$arch" || "$arch" == "$(uname -m)"* ]] || die 'the package is for %s, and the host is %s' "$arch" "$(uname -m)"
  chmod 0755 "$PKG_DIR/cloudd"
  ok 'package: AgentVerse OS %s (%s)' "$(jq -r .version "$PKG_DIR/manifest.json")" "$(jq -r '.build // "?"' "$PKG_DIR/manifest.json")"
}
# the cloudd binary source: the package → CLOUDD_BIN → a build in the checkout → the binary at the root
# of the unpacked package
cloudd_source() {
  if [[ -n "$PKG_DIR" ]]; then echo "$PKG_DIR/cloudd"; return; fi
  for c in "$CLOUDD_BIN" "$REPO/cloudd/target/release/cloudd" "$REPO/cloudd"; do [[ -n "$c" && -f "$c" && -x "$c" ]] && { echo "$c"; return; }; done
  echo ""
}
templates_dir() { for d in "$REPO/templates/incus" "${PKG_DIR:+$PKG_DIR/templates/incus}"; do [[ -n "$d" && -f "$d/main.tf" ]] && { echo "$d"; return; }; done; echo ""; }

# --------------------------------------------------------------------------------------------------------------
# steps
step_preflight() {
  log 'checking the host'
  need_root
  local id ver
  # shellcheck source=/dev/null
  id="$(. /etc/os-release && echo "${ID:-}")"; ver="$(. /etc/os-release && echo "${VERSION_ID:-0}")"
  if [[ "$id" == ubuntu ]]; then (( ${ver%%.*} >= 22 )) || die 'Ubuntu 22.04 or later is needed (here %s)' "$ver"; ok "Ubuntu $ver"
  else warn 'tested on Ubuntu, here it is %s %s — going on at your own risk' "$id" "$ver"; fi
  case "$(uname -m)" in x86_64|aarch64) ok 'architecture %s' "$(uname -m)" ;; *) die 'architecture %s is not supported' "$(uname -m)" ;; esac
  have systemctl || die 'systemd is needed'
  for f in host/install-host.sh host/zfs-layout.sh host/docker-daemon.json coder/docker-compose.yml edge/docker-compose.yml edge/Caddyfile.bootstrap systemd/cloudd.service komodo/ferretdb.compose.yaml komodo/compose.env.template komodo/compose.override.yaml update.sh; do
    [[ -f "$HERE/$f" ]] || die 'no file %s/%s — the whole bootstrap/ directory is needed (a git checkout or an unpacked update package)' "$HERE" "$f"
  done
  local mem free
  mem="$(awk '/MemTotal/ {print int($2/1024/1024)}' /proc/meminfo)"
  if (( mem >= 4 )); then ok 'memory %s GB' "${mem}"; else warn 'memory %s GB — little for Coder, Komodo and workspaces (8 GB or more is recommended)' "${mem}"; fi
  free="$(df -BG --output=avail / | tail -1 | tr -dc 0-9)"
  if (( free >= 20 )); then ok 'free on /: %s GB' "${free}"; else warn '%s GB free on / — little (20 GB or more is recommended; the Docker images live in /var/lib/docker when not on ZFS)' "${free}"; fi
  if curl -fsS -m 8 -o /dev/null https://tailscale.com/ && curl -fsS -m 8 -o /dev/null https://download.docker.com/; then ok 'the internet is there'; else warn 'tailscale.com or download.docker.com is out of reach — installing the packages may fail'; fi
  local p
  for p in 80 443 8444 8445; do
    if ss -ltn 2>/dev/null | awk '{print $4}' | grep -qE "[:.]$p\$" && ! docker ps --format '{{.Names}}' 2>/dev/null | grep -q '^cloudos-edge$'; then warn 'port %s is taken — the edge Caddy will not come up' "$p"; fi
  done
  resolve_package
  local src; src="$(cloudd_source)"
  [[ -n "$src" ]] || die 'neither PACKAGE nor a built cloudd binary is there. Build a package on a developer'\''s machine (scripts/release.sh → dist/agentverse-os-*.tar.gz) and set PACKAGE=…, or give a built binary: CLOUDD_BIN=…'
  ok 'source of the core: %s' "$src"
}

step_zfs() {
  log 'ZFS: the pool and the datasets'
  export DEBIAN_FRONTEND=noninteractive
  have zpool || { apt-get update -q && apt-get install -y -q zfsutils-linux; }
  if zpool list tank >/dev/null 2>&1; then
    ARC_MAX_GB="$ARC_MAX_GB" "$HERE/host/zfs-layout.sh" datasets
  elif [[ -n "${DISKS:-}" ]]; then
    printf "$(F '%sThe pool tank will be made on these disks (all data on them will be destroyed):%s\n')" "$c_bold" "$c_off"
    # shellcheck disable=SC2086
    lsblk -o NAME,SIZE,MODEL,FSTYPE,MOUNTPOINTS $DISKS 2>/dev/null || true
    if [[ "${DISKS_FORCE:-}" != 1 ]]; then confirm 'Go on?' || die 'cancelled (without questions: DISKS_FORCE=1)'; fi
    DISKS="$DISKS" ARC_MAX_GB="$ARC_MAX_GB" "$HERE/host/zfs-layout.sh" create
  else
    warn 'no pool tank, and DISKS is not set — skipped: the data goes to the root file system, Incus runs on the dir driver; ZFS snapshots and backups will not work'
    mkdir -p /srv/apps /srv/postgres /srv/backups /var/lib/docker
  fi
}

step_host() {
  log 'host: Docker, Incus, sysctl, firewall'
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -q && apt-get install -y -q curl ca-certificates gnupg jq zfsutils-linux restic rsync openssl iproute2
  have docker || "$HERE/host/install-host.sh" docker
  have incus  || "$HERE/host/install-host.sh" incus
  incus storage show default >/dev/null 2>&1 || "$HERE/host/install-host.sh" incus
  "$HERE/host/install-host.sh" firewall
  usermod -aG docker,incus-admin "${SUDO_USER:-root}" 2>/dev/null || true
  ok "Docker $(docker --version | awk '{print $3}' | tr -d ,) · Incus $(incus version 2>/dev/null | head -1)"
}

step_tailscale() {
  log 'Tailscale: the overlay network, the name of the core and the certificate'
  if ! have tailscale; then
    local sh; sh="$(mktemp)"
    if curl -fsSL https://tailscale.com/install.sh -o "$sh" && sh "$sh"; then ok 'Tailscale is installed'; else warn 'Tailscale is not installed (no network, or the repository is out of reach) — going on by IP; later: sudo %s tailscale' "$0"; rm -f "$sh"; resolve_edge_host; return 0; fi
    rm -f "$sh"
  fi
  systemctl enable --now tailscaled
  wait_for 20 "$(T 'tailscaled coming up')" tailscale status --json || true
  if [[ "$(ts_state)" != Running ]]; then ts_authorize || true; fi
  if [[ "$(ts_state)" == Running ]]; then
    ts_apply_prefs
    ok 'the node in the tailnet: %s · %s · Tailscale %s' "$(ts_dnsname)" "$(ts_ipv4)" "$(tailscale version | head -1)"
    ts_wait_dns_https || true
  fi
  resolve_edge_host
  ok 'address of the core: https://%s/ (certificate: %s)' "$EDGE_HOST" "$([[ $TLS_INTERNAL == false ]] && T "Let's Encrypt through tailscaled" || T 'the internal CA — for now, until there is a Tailscale name')"
  # the step was called separately after the install: apply the new name to
  # the core and Coder
  if [[ -f "$ENV_FILE" && -n "$(env_get CLOUDD_EDGE_HOST "$ENV_FILE")" && "$(env_get CLOUDD_EDGE_HOST "$ENV_FILE")" != "$EDGE_HOST" ]]; then
    warn 'the name of the core changes: %s → %s — updating cloudd.env, restarting cloudd and Coder' "$(env_get CLOUDD_EDGE_HOST "$ENV_FILE")" "$EDGE_HOST"
    write_edge_env
    systemctl try-restart cloudd 2>/dev/null || true
    if docker ps --format '{{.Names}}' | grep -q coder; then step_coder_compose; warn 'Coder has a new access URL — the running workspaces have to be restarted (the card of the project → stop → start)'; fi
  fi
}

# Coder deployed earlier under a different compose project name (e.g. by the spike): the project and file from the
# container labels. Otherwise `compose -p cloudos-coder up` would bring up a second Coder and a second PostgreSQL on
# the same /srv/postgres/coder.
existing_coder_project() {
  local c; c="$(docker ps -q --filter ancestor=ghcr.io/coder/coder --filter status=running 2>/dev/null | head -1)"
  [[ -z "$c" ]] && c="$(docker ps -q --filter name=coder --filter status=running 2>/dev/null | while read -r id; do docker inspect "$id" --format '{{.Config.Image}} {{.Id}}' | grep -E '^ghcr.io/coder/coder' | cut -d' ' -f2; done | head -1)"
  [[ -n "$c" ]] || return 1
  docker inspect "$c" --format '{{index .Config.Labels "com.docker.compose.project"}}|{{index .Config.Labels "com.docker.compose.project.config_files"}}|{{index .Config.Labels "com.docker.compose.project.working_dir"}}'
}
step_coder_compose() { # bring up/rebuild the Coder compose with the current EDGE_HOST
  resolve_edge_host
  mkdir -p /srv/postgres/coder
  export EDGE_HOST INCUS_ADMIN_GID; INCUS_ADMIN_GID="$(getent group incus-admin | cut -d: -f3)"
  local proj="cloudos-coder" file="$HERE/coder/docker-compose.yml" dir="" ex
  if ex="$(existing_coder_project)" && [[ -n "$ex" ]]; then
    IFS='|' read -r eproj efile edir <<< "$ex"
    if [[ -n "$eproj" && "$eproj" != "$proj" ]]; then
      if [[ -n "$efile" && -f "${efile%%,*}" ]]; then
        proj="$eproj"; file="${efile%%,*}"; dir="$edir"
        warn 'Coder is deployed already by the compose project "%s" (%s) — updating it, not making a second one' "$proj" "$file"
      else
        die 'Coder is run already by the project "%s", but its compose file (%s) was not found: change CODER_ACCESS_URL there yourself and restart it, or there will be a second Coder and a second PostgreSQL on /srv/postgres/coder' "$eproj" "$efile"
      fi
    fi
  fi
  docker compose -p "$proj" -f "$file" ${dir:+--project-directory "$dir"} up -d
  wait_for 120 "Coder /healthz" curl -fs -m 2 http://127.0.0.1:7080/healthz
}

step_coder() {
  log "Coder + PostgreSQL"
  step_coder_compose
  have coder || { local sh; sh="$(mktemp)"; curl -fsSL https://coder.com/install.sh -o "$sh" && sh "$sh" --method standalone >/dev/null; rm -f "$sh"; }
  local pw; pw="$(admin_password)"
  if ! coder_cli users list >/dev/null 2>&1; then
    coder login http://127.0.0.1:7080 --first-user-username admin --first-user-email "$ADMIN_EMAIL" --first-user-password "$pw" --first-user-trial=false </dev/null >/dev/null 2>&1 || true
  fi
  if [[ -z "$(env_get CLOUDD_CODER_TOKEN "$ENV_FILE")" ]]; then
    # a non-interactive session: sign in with the administrator password via the API, then a one-year token
    # with a unique name
    local sess tok
    sess="$(curl -fsS -m 10 -X POST http://127.0.0.1:7080/api/v2/users/login -H 'Content-Type: application/json' -d "$(jq -cn --arg e "$ADMIN_EMAIL" --arg p "$pw" '{email: $e, password: $p}')" 2>/dev/null | jq -r '.session_token // empty' || true)"
    if [[ -n "$sess" ]]; then
      tok="$(CODER_URL=http://127.0.0.1:7080 CODER_SESSION_TOKEN="$sess" coder tokens create --lifetime 8760h --name "cloudd-$(date +%s)" </dev/null 2>/dev/null | grep -oE '[A-Za-z0-9]{10}-[A-Za-z0-9]{22}' | head -1 || true)"
    else
      tok="$(coder tokens create --lifetime 8760h --name "cloudd-$(date +%s)" </dev/null 2>/dev/null | grep -oE '[A-Za-z0-9]{10}-[A-Za-z0-9]{22}' | head -1 || true)"
    fi
    if [[ -n "$tok" ]]; then env_set "$ENV_FILE" CLOUDD_CODER_TOKEN "$tok"; ok 'the Coder token for cloudd is made'
    else warn 'no Coder token (the administrator %s could not sign in). Check the password CLOUDOS_ADMIN_PASSWORD in %s and repeat: sudo %s coder' "$ADMIN_EMAIL" "$ENV_FILE" "$0"; fi
  fi
}

# Host addresses other than loopback where a container of the Komodo project publishes a port, one per line (`docker port`
# prints "9120/tcp -> 0.0.0.0:9120"). Komodo's agent holds the host's Docker socket: its panel is not for the network.
komodo_open_ports() {
  local id
  for id in $(docker ps -q --filter label=com.docker.compose.project=komodo); do docker port "$id"; done | awk '{print $NF}' | grep -vE '^(127\.[0-9.]+|\[::1\]):[0-9]+$' || true
}

# Names of the panel's variables (KOMODO_*) in the environment of the installer's agent, one per line. None is expected:
# compose.override.yaml hands Periphery its own variables only — it holds the host's docker.sock and runs every stack's
# `docker compose`, which reads its environment. A Docker Compose that does not know `!override` (older than 2.24.4)
# joins the two files' lists instead and gives it the whole compose.env.
komodo_agent_panel_vars() {
  local id
  for id in $(docker ps -q --filter label=com.docker.compose.project=komodo --filter label=com.docker.compose.service=periphery); do
    docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$id"
  done | sed -n 's/^\(KOMODO_[A-Za-z0-9_]*\)=.*/\1/p' | sort -u
}

step_komodo() {
  log "Komodo (App Runtime)"
  mkdir -p "$KOMODO_DIR/periphery"
  [[ -f "$KOMODO_DIR/ferretdb.compose.yaml" ]] || install -m 0644 "$HERE/komodo/ferretdb.compose.yaml" "$KOMODO_DIR/ferretdb.compose.yaml"
  install -m 0644 "$HERE/komodo/compose.override.yaml" "$KOMODO_DIR/compose.override.yaml"
  if [[ ! -f "$KOMODO_DIR/compose.env" ]]; then
    install -m 0600 "$HERE/komodo/compose.env.template" "$KOMODO_DIR/compose.env"
    local pw; pw="$(admin_password)"
    env_set "$KOMODO_DIR/compose.env" KOMODO_HOST http://127.0.0.1:9120
    env_set "$KOMODO_DIR/compose.env" KOMODO_INIT_ADMIN_PASSWORD "$pw"
    env_set "$KOMODO_DIR/compose.env" KOMODO_WEBHOOK_SECRET "$(rand)"
    env_set "$KOMODO_DIR/compose.env" KOMODO_JWT_SECRET "$(rand 24)"
    env_set "$KOMODO_DIR/compose.env" KOMODO_DATABASE_PASSWORD "$(rand 12)"
    env_set "$KOMODO_DIR/compose.env" PERIPHERY_ROOT_DIRECTORY "$KOMODO_DIR/periphery"
    env_set "$KOMODO_DIR/compose.env" KOMODO_DISABLE_USER_REGISTRATION true
    grep -qE 'changeme|a_random' "$KOMODO_DIR/compose.env" && die 'compose.env still has default values — the template bootstrap/komodo/compose.env.template is not what the installer expects'
  fi
  (cd "$KOMODO_DIR" && docker compose -p komodo --env-file compose.env -f ferretdb.compose.yaml -f compose.override.yaml up -d)
  local open; open="$(komodo_open_ports)"
  [[ -z "$open" ]] || die 'Komodo is published not on localhost alone (%s), and its agent has full access to Docker. In %s/ferretdb.compose.yaml and compose.override.yaml the port of the panel has to be "127.0.0.1:9120:9120" (the !override tag needs Docker Compose 2.24.4 or later); fix it and repeat: sudo %s komodo' "${open//$'\n'/, }" "$KOMODO_DIR" "$0"
  local leaked; leaked="$(komodo_agent_panel_vars)"
  [[ -z "$leaked" ]] || die 'the installer'\''s agent (Periphery) was given the variables of the Komodo panel (%s): its passwords are with whoever holds the Docker socket. Most likely Docker Compose on this server does not know the !override tag in %s/compose.override.yaml (Compose 2.24.4 or later is needed): update Docker and repeat the step komodo' "${leaked//$'\n'/, }" "$KOMODO_DIR"
  wait_for 180 "$(T 'Komodo on :9120')" curl -fs -m 2 http://127.0.0.1:9120/
  local cur; cur="$(env_get CLOUDD_KOMODO_KEY "$ENV_FILE")"
  if [[ -z "$cur" || "$cur" == null ]]; then
    sleep 5
    local pw jwt resp k s; pw="$(env_get KOMODO_INIT_ADMIN_PASSWORD "$KOMODO_DIR/compose.env")"
    jwt="$(curl -fsS -m 15 -X POST http://127.0.0.1:9120/auth/login -H 'Content-Type: application/json' -d "$(jq -cn --arg p "$pw" '{type: "LoginLocalUser", params: {username: "admin", password: $p}}')" | jq -r '.data.jwt // empty' || true)"
    [[ -n "$jwt" ]] || die 'could not sign in to Komodo (the admin password of %s/compose.env)' "$KOMODO_DIR"
    resp="$(curl -fsS -m 15 -X POST http://127.0.0.1:9120/auth/manage -H "Authorization: Bearer $jwt" -H 'Content-Type: application/json' -d '{"type":"CreateApiKey","params":{"name":"cloudd","expires":0}}' || true)"
    k="$(jq -r '.key // empty' <<< "$resp")"; s="$(jq -r '.secret // empty' <<< "$resp")"
    [[ -n "$k" && -n "$s" ]] || die 'Komodo gave no API key: %s' "${resp:0:300}"
    env_set "$ENV_FILE" CLOUDD_KOMODO_KEY "$k"
    env_set "$ENV_FILE" CLOUDD_KOMODO_SECRET "$s"
    ok 'the Komodo API key for cloudd is made'
  fi
}

step_edge() {
  # No shared read-only Docker proxy any more: an app that reads Docker gets its own view from the core, and the proxy
  # handed every container's environment to whoever could reach it. A host installed earlier keeps its proxy until its
  # apps are updated — `cloudd exposure` says so.
  log 'edge Caddy (cloudd loads its configuration)'
  docker network inspect coder-net >/dev/null 2>&1 || docker network create coder-net
  mkdir -p /var/run/tailscale   # the tailscaled socket directory is mounted into the edge; without Tailscale it is empty
  # tailscaled restarts on its own auto-update; by default systemd then recreates /run/tailscale, the edge container keeps the
  # old empty directory and cannot fetch the certificate — HTTPS by the tailnet name stops answering. Keep the directory.
  if systemctl cat tailscaled.service >/dev/null 2>&1; then
    mkdir -p /etc/systemd/system/tailscaled.service.d
    printf '[Service]\nRuntimeDirectoryPreserve=yes\n' > /etc/systemd/system/tailscaled.service.d/10-keep-runtime-dir.conf
    systemctl daemon-reload
  fi
  # sshd and tailscaled keep a little memory of their own out of reclaim: the way into a host that has run out of memory
  "$HERE/host/install-host.sh" access || warn 'the memory protection of SSH and Tailscale is not set — repeat: sudo %s/host/install-host.sh access' "$HERE"
  # the directory shared with the edge container: Caddy's admin socket, the sockets of cloudd and of the "Agents" service
  # . Created once and never recreated — the container would be left with the old empty one
  mkdir -p /run/cloudos-edge
  docker compose -p cloudos-edge -f "$HERE/edge/docker-compose.yml" up -d
  wait_for 60 "Admin API Caddy" curl -fs -m 2 --unix-socket /run/cloudos-edge/admin.sock http://edge/config/ || die 'the edge Caddy did not come up: docker logs cloudos-edge'
  ok 'the edge is up (the root of the internal CA appears once the core loads the configuration — step cloudd)'
}

capture_ca() { # the root of Caddy's internal CA → $STATE/ca.crt (created by Caddy on the first configuration with tls internal)
  mkdir -p "$STATE"
  if wait_for 60 "$(T 'the root of the internal CA')" docker cp cloudos-edge:/data/caddy/pki/authorities/local/root.crt "$STATE/ca.crt"; then
    chmod 0644 "$STATE/ca.crt"; ok 'root of the CA: %s/ca.crt (for devices: https://%s/api/ca.crt)' "$STATE" "$EDGE_HOST"
  else warn 'the root of the internal CA was not got — for now devices have to accept the certificate by hand'; fi
}

step_cloudd() {
  log 'cloudd (the core and Desktop)'
  resolve_package
  local src; src="$(cloudd_source)"
  [[ -n "$src" ]] || die 'no cloudd binary: set PACKAGE=…tar.gz (scripts/release.sh) or CLOUDD_BIN=…'
  install -m 0755 "$src" /usr/local/bin/cloudd
  mkdir -p "$STATE/repo/store" "$STATE/repo/projects" /etc/cloudos
  # the Store catalog: from the checkout — only what is not there yet (do not roll back fresher runtime manifests); from the package — hand-written
  # manifests, they are authoritative
  if [[ -d "$REPO/store" ]]; then rsync -a --ignore-existing --exclude compose.override.yaml --exclude login.yaml "$REPO/store/" "$STATE/repo/store/"; fi
  if [[ -n "$PKG_DIR" && -d "$PKG_DIR/store" ]]; then rsync -a --exclude compose.override.yaml --exclude login.yaml "$PKG_DIR/store/" "$STATE/repo/store/"; fi
  # projects/ is runtime state, not copied from the checkout (the examples would resurrect deleted
  # projects)
  write_edge_env
  env_set "$ENV_FILE" CLOUDD_REPO_DIR "$STATE/repo"
  env_set "$ENV_FILE" CLOUDD_STATE_DIR "$STATE"
  env_set "$ENV_FILE" CLOUDD_CODER_URL http://127.0.0.1:7080
  env_set "$ENV_FILE" CLOUDD_CODER_PORT 8444
  env_set "$ENV_FILE" CLOUDD_AGENTS_PORT 8445
  env_set "$ENV_FILE" CLOUDD_CODER_TEMPLATE cloudos-incus
  env_set "$ENV_FILE" CLOUDD_KOMODO_URL http://127.0.0.1:9120
  env_set "$ENV_FILE" CLOUDD_KOMODO_SERVER Local
  env_set "$ENV_FILE" CLOUDD_EDGE_CONTAINER cloudos-edge
  # the language of this terminal is the one the core speaks until a page has named another (cloudd/src/i18n.rs)
  if [[ "$L" != en && -z "$(env_get AGENTVERSE_LANG "$ENV_FILE")" ]]; then env_set "$ENV_FILE" AGENTVERSE_LANG "$L"; fi
  if [[ -n "$ADMIN_EMAIL_EXPLICIT" || -z "$(env_get CLOUDOS_ADMIN_EMAIL "$ENV_FILE")" ]]; then env_set "$ENV_FILE" CLOUDOS_ADMIN_EMAIL "$ADMIN_EMAIL"; fi
  # the install key on the core's loopback port: a new installation (the core has never run here) asks every caller
  # for it from the start; an existing one keeps whatever it has, or report by default
  if [[ ! -e "$STATE/cloudd.db" ]] && ! grep -q '^CLOUDD_LOOPBACK_KEY=' "$ENV_FILE" 2>/dev/null; then env_set "$ENV_FILE" CLOUDD_LOOPBACK_KEY enforce; fi
  # the panel guard: on a new installation the control panel is served only while the core can show it is closed to the
  # workspace networks; an existing one keeps whatever it has, or report by default
  if [[ ! -e "$STATE/cloudd.db" ]] && ! grep -q '^CLOUDD_PANEL_GUARD=' "$ENV_FILE" 2>/dev/null; then env_set "$ENV_FILE" CLOUDD_PANEL_GUARD enforce; fi
  admin_password >/dev/null
  chmod 0600 "$ENV_FILE"
  install -m 0644 "$HERE/systemd/cloudd.service" /etc/systemd/system/cloudd.service
  install -m 0755 "$HERE/update.sh" /usr/local/bin/agentverse-update
  install -D -m 0644 "$HERE/i18n.sh" /usr/local/lib/agentverse/i18n.sh
  systemctl daemon-reload && systemctl enable --now cloudd && systemctl restart cloudd
  wait_for 60 "$(T 'cloudd on :7100')" curl -fs -m 2 http://127.0.0.1:7100/api/status || die 'cloudd did not come up: journalctl -u cloudd -n 50'
  ok 'cloudd %s listens on 127.0.0.1:7100; updates: sudo agentverse-update' "$(curl -s http://127.0.0.1:7100/api/status | jq -r '"\(.version) (\(.build // "dev"))"')"
  if [[ "$TLS_INTERNAL" == true ]]; then capture_ca; fi
}

step_catalog() {
  log 'the Store catalog'
  local n; n="$(find "$STATE/repo/store" -mindepth 2 -maxdepth 2 -name manifest.yaml 2>/dev/null | wc -l)"
  if [[ "${IMPORT_CATALOG:-}" == 1 || "$n" -lt 50 ]]; then
    echo "$(T 'manifests: %s — importing the catalogs of Runtipi, Coolify and Umbrel (1–3 minutes, the internet is needed)…' "$n")"
    CLOUDD_REPO_DIR="$STATE/repo" timeout 15m cloudd store import all --dir "$STATE/repo/store" || warn 'the import of the catalog failed — to repeat later: sudo agentverse-update --catalog'
    n="$(find "$STATE/repo/store" -mindepth 2 -maxdepth 2 -name manifest.yaml | wc -l)"
  else
    echo "$(T 'the catalog of the package (upstream was not asked); to update later: sudo agentverse-update --catalog')"
  fi
  ok 'manifests in the catalog: %s' "$n"
}

step_template() {
  log 'the template Coder → Incus'
  local dir; dir="$(templates_dir)"
  [[ -n "$dir" ]] || die 'no templates/incus in the checkout nor in the package — the template cloudos-incus cannot be made; take a full update package or a git checkout'
  [[ -f "$STATE/ca.crt" ]] && cp "$STATE/ca.crt" "$dir/ca.crt"
  rm -rf "$dir/.terraform" "$dir/"*.tfstate*
  if coder_cli templates push cloudos-incus -d "$dir" -y --message "bootstrap $(date -Is)" >/dev/null; then ok 'the template cloudos-incus is updated'; else warn 'the template was not uploaded — repeat: sudo %s template' "$0"; fi
}

step_verify() {
  log 'check'
  resolve_edge_host
  cloudd status || true
  local cacert=(); [[ "$TLS_INTERNAL" == true && -f "$STATE/ca.crt" ]] && cacert=(--cacert "$STATE/ca.crt")
  curl -s "${cacert[@]}" -m 8 -o /dev/null -w "Desktop https://$EDGE_HOST/ → %{http_code}\n" "https://$EDGE_HOST/" || warn 'Desktop did not answer at https://%s/ (the certificate is still being issued, or the name does not resolve on the host)' "$EDGE_HOST"
  curl -s "${cacert[@]}" -m 8 -o /dev/null -w "Coder   https://$EDGE_HOST:8444/ → %{http_code}\n" "https://$EDGE_HOST:8444/healthz" || true
  printf "$(F '\n%s┌ AgentVerse OS is installed%s\n')" "$c_bold" "$c_off"
  printf '│ Desktop:    https://%s/\n' "$EDGE_HOST"
  printf "$(F '│ Coder:      https://%s:8444/  (login: %s; password: sudo grep CLOUDOS_ADMIN_PASSWORD %s — the same for admin in Komodo)\n')" "$EDGE_HOST" "$ADMIN_EMAIL" "$ENV_FILE"
  printf "$(F '│ Agents:     https://%s/agents/  · as an app of its own on a phone: https://%s:8445/agents/\n')" "$EDGE_HOST" "$EDGE_HOST"
  if [[ "$(ts_state)" == Running ]]; then printf '│ Tailscale:  %s · %s\n' "$(ts_dnsname)" "$(ts_ipv4)"; else printf "$(F '│ Tailscale:  not connected — the first-run wizard gives a link to authorize it\n')"; fi
  if [[ "$TLS_INTERNAL" == true ]]; then
    printf "$(F '│ Certificate: the internal CA (the browser warns; the root: https://%s/api/ca.crt).\n')" "$EDGE_HOST"
    if [[ "$(ts_state)" == Running ]]; then printf "$(F '│             Switch on MagicDNS and HTTPS Certificates at %s, then sudo %s tailscale — the core moves to %s with Let’s Encrypt.\n')" "$TS_ADMIN_DNS" "$0" "$(ts_dnsname)"
    else printf "$(F '│             Once Tailscale is connected (the first-run wizard or sudo %s tailscale), the core moves to the node name with Let’s Encrypt.\n')" "$0"; fi
  else printf "$(F '│ Certificate: Let’s Encrypt through tailscaled\n')"; fi
  printf "$(F '│ Next:       open Desktop — the first-run wizard checks the network and makes the first project.\n')"
  printf "$(F '│ Updates:    the window "Updates" in Desktop or sudo agentverse-update (package, channel, apps, components, host).\n')"
  printf "$(F '└ Log:        %s\n')" "$LOG"
}

# ------------------------------------------------------------------------------------------------------------- run
main() {
  local arg="${1:-all}"
  case "$arg" in -h|--help|help) usage; exit 0 ;; esac
  need_root
  local steps
  case "$arg" in
    preflight|zfs|host|tailscale|coder|komodo|edge|cloudd|catalog|template|verify) steps=("$@") ;;
    all) steps=(preflight zfs host tailscale coder komodo edge cloudd catalog template verify) ;;
    *) usage; die 'unknown step "%s"' "$arg" ;;
  esac
  for s in "${steps[@]}"; do [[ "$s" =~ ^(preflight|zfs|host|tailscale|coder|komodo|edge|cloudd|catalog|template|verify)$ ]] || die 'unknown step "%s"' "$s"; done
  mkdir -p "$(dirname "$LOG")"; [[ -f "$LOG" ]] || install -m 0600 /dev/null "$LOG"; chmod 0600 "$LOG"
  exec > >(tee -a "$LOG") 2>&1; TEE_PID=$!
  printf '\n### %s · agentverse install %s\n' "$(date -Is)" "${steps[*]}"
  to_secs "$TAILSCALE_WAIT" >/dev/null
  for STEP in "${steps[@]}"; do "step_$STEP"; done
  STEP=""
}
main "$@"
