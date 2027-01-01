#!/usr/bin/env bash
# AgentVerse OS · update from the host: the same as the "Updates" window in Desktop, but from the console and cron.
# Installed as /usr/local/bin/agentverse-update (bootstrap/install.sh). Works through the core API on 127.0.0.1:7100; if the
# core does not answer, the package is installed directly (with .prev and rollback). Needs curl and jq.
#
#   sudo agentverse-update                                  # status: version, channel, what can be updated (the same: --status)
#   sudo agentverse-update <package.tar.gz | https-URL>     # install the agentverse-os-<version>-<arch>.tar.gz package (--sha256 <hex> — verify the file)
#   sudo agentverse-update --channel https://…/stable.json  # set the update channel, check and install a newer one if there is
#   sudo agentverse-update --check                          # only check the channel (code 0 — there is an update, 1 — none, 2 — the channel is unavailable)
#   sudo agentverse-update --apps                           # update the apps with changes in the catalog (--apps-all — all, including floating tags)
#   sudo agentverse-update --components [project]           # edge / Coder / Komodo / docker proxy: docker compose pull && up -d (without a project — all four)
#   sudo agentverse-update --catalog                        # re-import the Store catalog from upstream
#   sudo agentverse-update --host                           # apt upgrade of the host packages (Docker, Incus, Tailscale are left alone: --host-all)
#   sudo agentverse-update --rollback                       # bring back the previous core version (.prev)
#   sudo agentverse-update --all                            # the package from the channel (if newer) + apps + components + host — for cron with --yes
#   --yes, -y                                               # no questions (without a terminal questions count as a refusal)
#   API=http://host:port/api                                # another core address (default http://127.0.0.1:7100/api)
#   CLOUDD_INTERNAL_KEY=/path                               # the install key the core asks for on loopback (default /var/lib/cloudos/internal.token)
set -Eeuo pipefail
API="${API:-http://127.0.0.1:7100/api}"
BIN=/usr/local/bin/cloudd
STATE=/var/lib/cloudos
YES="${YES:-}"
SHA=""
KNOWN_COMPONENTS='^(Edge|Coder|Komodo|Docker)'
# the texts are in English here; in the language of the terminal — by i18n.sh, which the installer puts beside
T() { local f="$1"; shift; if (( $# )); then printf -- "$f" "$@"; else printf '%s' "$f"; fi; }; F() { printf '%s' "$1"; }; L=en
for f in "$(dirname "$0")/i18n.sh" /usr/local/lib/agentverse/i18n.sh; do if [[ -r "$f" ]]; then . "$f"; break; fi; done

c_bold=$'\033[1m'; c_ok=$'\033[32m'; c_warn=$'\033[33m'; c_err=$'\033[31m'; c_off=$'\033[0m'
log()  { printf '\n%s== %s%s\n' "$c_bold" "$(T "$@")" "$c_off"; }
ok()   { printf '%s✓%s %s\n' "$c_ok" "$c_off" "$(T "$@")"; }
warn() { printf '%s! %s%s\n' "$c_warn" "$(T "$@")" "$c_off"; }
die()  { printf '%s✗ %s%s\n' "$c_err" "$(T "$@")" "$c_off" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
need_root() { [[ $EUID -eq 0 ]] || die 'run it with sudo'; }
usage() { sed -n '2,/^set /{/^set /!p}' "$0" | sed 's/^# \{0,1\}//'; }
confirm() { # yes — only explicitly: --yes or an answer in the terminal; without a terminal a question counts as a refusal
  [[ -n "$YES" ]] && return 0
  if [[ ! -t 0 ]]; then warn 'no terminal — add --yes to confirm: %s' "$(T "$@")"; return 1; fi
  local a=""; read -r -p "$(T "$@") [y/N] " a; [[ "$a" == [yY] ]]
}
for t in curl jq; do have "$t" || die 'the command %s is needed (apt install %s)' "$t" "$t"; done
TMP=""; KEYH=""; trap '[[ -n "$TMP" ]] && rm -rf "$TMP"; [[ -n "$KEYH" ]] && rm -f "$KEYH"' EXIT

# ------------------------------------------------------------------------------------------------------------ API The
# core's loopback port asks every /api/ request for the install key (CLOUDD_LOOPBACK_KEY). curl reads the header from
# a 0600 file, so the key never shows in the process list; only a core on a loopback address gets it.
KEY_FILE="${CLOUDD_INTERNAL_KEY:-$STATE/internal.token}"
LOOPBACK_RE='^http://(127\.[0-9.]+|localhost|\[::1\])(:[0-9]+)?(/|$)'
if [[ -r "$KEY_FILE" && "$API" =~ $LOOPBACK_RE ]]; then
  KEYH="$(mktemp)"; chmod 0600 "$KEYH"
  { printf 'x-cloudos-internal: '; tr -d '[:space:]' < "$KEY_FILE"; printf '\n'; } > "$KEYH"
fi
core_curl() { if [[ -n "$KEYH" ]]; then curl -H "@$KEYH" -H "x-agentverse-lang: $L;once" "$@"; else curl -H "x-agentverse-lang: $L;once" "$@"; fi; }   # every curl to the core
core_up() { core_curl -fs -m 4 "$API/status" >/dev/null 2>&1; }
api() { # api METHOD path [json] [timeout] → the answer body on stdout; on failure — the error text on stdout and code 1 (no exit,
  # so it can be called in a subshell: if r="$(api …)"; then …; else warn
  # "$r"; fi)
  local m="$1" p="$2" body="${3:-}" tmo="${4:-900}" out code
  if ! out="$(core_curl -s -m "$tmo" -X "$m" -H 'Content-Type: application/json' ${body:+-d "$body"} -w '\n%{http_code}' "$API$p")"; then printf "$(F 'the core does not answer at %s%s')" "$API" "$p"; return 1; fi
  code="${out##*$'\n'}"; out="${out%$'\n'*}"
  if [[ "$code" != 2* ]]; then printf '%s %s → HTTP %s: %s' "$m" "$p" "$code" "$(echo "$out" | jq -r '.error // .' 2>/dev/null | head -c 400)"; return 1; fi
  printf '%s' "$out"
}
must() { local out; out="$(api "$@")" || die "$out"; printf '%s' "$out"; }    # the same, but stopping the script
jbody() { jq -cn "$@"; }
ver_of() { api GET /status | jq -r '"\(.version) (\(.build // "dev"))"' 2>/dev/null || echo "?"; }
wait_core() { # wait_core <sec> — wait for the core to answer
  local end=$(( $(date +%s) + ${1:-60} ))
  while ! core_up; do (( $(date +%s) >= end )) && return 1; sleep 2; done
}
# after apply/rollback: wait until the core restarts and reports (update.applied.pending → false), not merely answers
wait_applied() { # wait_applied <build before> [sec] → prints result (ok | version_mismatch | rolled_back | timeout)
  local before="$1" end=$(( $(date +%s) + ${2:-120} )) u pending build res
  sleep 3
  while (( $(date +%s) < end )); do
    if u="$(api GET /updates 2>/dev/null)"; then
      pending="$(echo "$u" | jq -r '.system.last_applied.pending // false')"
      build="$(echo "$u" | jq -r '.system.version + " " + .system.build')"
      res="$(echo "$u" | jq -r '.system.last_applied.result // empty')"
      if [[ "$(echo "$u" | jq -r '.system.last_applied.rolled_back // false')" == true && "$build" != "$before" ]]; then echo rolled_back; return 0; fi
      if [[ "$pending" == false && -n "$res" ]]; then echo "$res"; return 0; fi
    fi
    sleep 2
  done
  echo timeout
}
report_applied() { # report_applied <result> <expected version>
  case "$1" in
    ok) ok 'done: %s' "$(ver_of)" ;;
    version_mismatch) warn 'the new version did not come up — the watchdog put the former one back: %s runs, %s was expected. The reason is in %s/updates/restart.log and journalctl -u cloudd -n 100; the broken binary is kept as %s.failed' "$(ver_of)" "$2" "$STATE" "$BIN"; return 1 ;;
    rolled_back) ok 'rolled back: %s' "$(ver_of)" ;;
    timeout) warn 'the core gave no report in 2 minutes (answering now: %s); see %s/updates/restart.log' "$(ver_of)" "$STATE"; return 1 ;;
    *) warn 'result of the installation: %s (%s runs); see %s/updates/restart.log' "$1" "$(ver_of)" "$STATE" ;;
  esac
}

# ------------------------------------------------------------------------------------------------------------ status
do_status() {
  core_up || die 'the core does not answer at %s — check systemctl status cloudd; a package can be installed directly: sudo %s <package.tar.gz>' "$API" "$0"
  local u; u="$(must GET /updates)"
  printf "$(F '%sAgentVerse OS%s %s · build %s · %s\n')" "$c_bold" "$c_off" "$(echo "$u" | jq -r .system.version)" "$(echo "$u" | jq -r '.system.build')" "$(echo "$u" | jq -r .system.binary)"
  local la; la="$(echo "$u" | jq -r '.system.last_applied.result // empty')"
  [[ -n "$la" && "$la" != ok ]] && warn 'last installation: %s (%s) — see %s/updates/restart.log' "$la" "$(echo "$u" | jq -r '.system.last_applied.at // "?"')" "$STATE"
  local ch; ch="$(echo "$u" | jq -r '.system.channel_url // empty')"
  if [[ -n "$ch" ]]; then
    printf "$(F 'channel: %s\n')" "$ch"
    if echo "$u" | jq -e '.system.latest' >/dev/null; then
      if [[ "$(echo "$u" | jq -r .system.available)" == true ]]; then printf "$(F '  in the channel: %s  ← an update is available (sudo agentverse-update --channel %s)\n')" "$(echo "$u" | jq -r .system.latest.version)" "$ch"
      else printf "$(F '  in the channel: %s (yours is the latest)\n')" "$(echo "$u" | jq -r .system.latest.version)"; fi
    else printf '  %s\n' "$(echo "$u" | jq -r --arg none "$(T 'not checked yet: sudo agentverse-update --check')" '.system.check_error // $none')"; fi
  else printf "$(F 'no update channel is set (sudo agentverse-update --channel URL, or a package as a file)\n')"; fi
  echo "$u" | jq -r --arg p "$(T 'package')" --arg m "$(T 'Store manifests')" '.system.packages[] | "\($p): \(.file) — \(.version) (\(.build // "?")), \(.relation), \($m): \(.store_apps | length)"'
  if [[ "$(echo "$u" | jq -r .system.can_rollback)" == true ]]; then
    local pv; pv="$(echo "$u" | jq -r '.system.prev_version // empty')"; [[ -n "$pv" ]] || pv="$("$BIN.prev" --version 2>/dev/null | awk '{print $2}' || echo '?')"
    printf "$(F 'a rollback is possible: the former version %s (sudo agentverse-update --rollback)\n')" "$pv"
  fi
  printf "$(F '\n%sapps%s: %s with updates of %s installed (catalog: %s manifests)\n')" "$c_bold" "$c_off" "$(echo "$u" | jq '[.apps[] | select(.has_update)] | length')" "$(echo "$u" | jq '.apps | length')" "$(echo "$u" | jq .catalog.manifests)"
  echo "$u" | jq -r --arg c "$(T 'the compose has changed')" '.apps[] | select(.has_update) | "  \(.name): \(.installed_version // "—") → \(.catalog_version // "—")\(if .compose_changed then ", \($c)" else "" end)"'
  echo "$u" | jq -r --arg f "$(T 'floating tags')" --arg b "$(T 'updated by --apps-all')" '.apps[] | select((.has_update | not) and (.floating_tags | length > 0)) | "  \(.name): \($f) \(.floating_tags | join(", ")) — \($b)"'
  printf "$(F '\n%scomponents%s:\n')" "$c_bold" "$c_off"
  echo "$u" | jq -r --arg re "$KNOWN_COMPONENTS" --arg no "$(T 'not updated')" '.components[] | select(.known // (.title | test($re))) | "  \(.project): \(.title) — \(.containers | map("\(.name) [\(.state)]") | join(", "))\(if .updatable then "" else "  (\($no): \(.note // "?"))" end)"'
  local extra; extra="$(echo "$u" | jq -r --arg re "$KNOWN_COMPONENTS" '[.components[] | select(.known // (.title | test($re)) | not) | .project] | join(", ")')"
  [[ -n "$extra" ]] && printf "$(F '  other compose projects of the host (left alone): %s\n')" "$extra"
  return 0
}

do_check() { # 0 — there is an update, 1 — none, 2 — the channel is unavailable/not set
  core_up || { warn 'the core does not answer at %s' "$API"; return 2; }
  local s; if ! s="$(api POST /updates/check)"; then warn "$s"; return 2; fi
  if [[ "$(echo "$s" | jq -r .available)" == true ]]; then ok 'update %s is available (now %s)' "$(echo "$s" | jq -r .latest.version)" "$(echo "$s" | jq -r .version)"; return 0; fi
  if echo "$s" | jq -e '.latest' >/dev/null; then ok '%s in the channel — yours is the latest, %s' "$(echo "$s" | jq -r .latest.version)" "$(echo "$s" | jq -r .version)"; return 1; fi
  warn 'channel: %s' "$(echo "$s" | jq -r --arg none "$(T 'no data')" '.check_error // $none')"; return 2
}

# -------------------------------------------------------------------------------------------------------
# package through the core: upload, install, wait for the restart and the result
apply_via_core() {
  local file="$1" name; name="$(basename "$file")"
  local before; before="$(api GET /status | jq -r '.version + " " + (.build // "dev")')"
  local p code
  p="$(core_curl -s -m 600 -X POST --data-binary @"$file" -w '\n%{http_code}' "$API/updates/upload?name=$name")" || die 'the package could not be uploaded to the core'
  code="${p##*$'\n'}"; p="${p%$'\n'*}"
  [[ "$code" == 2* ]] || die 'the package was refused: %s' "$(echo "$p" | jq -r '.error // .')"
  local pkg ver rel; pkg="$(echo "$p" | jq -r .file)"; ver="$(echo "$p" | jq -r .version)"; rel="$(echo "$p" | jq -r .relation)"
  ok 'package %s is checked: version %s (%s than the current one), Store manifests: %s' "$pkg" "$ver" "$rel" "$(echo "$p" | jq '.store_apps | length')"
  if [[ "$(echo "$p" | jq -r .arch_ok)" != true ]]; then api DELETE "/updates/packages/$pkg" >/dev/null || true; die 'the package is built for another architecture (%s)' "$(echo "$p" | jq -r .arch)"; fi
  if [[ "$rel" != newer ]] && ! confirm 'Version %s is not later than the current one (%s). Install again?' "$ver" "$before"; then api DELETE "/updates/packages/$pkg" >/dev/null || true; die 'cancelled'; fi
  local r; r="$(must POST /updates/apply "$(jbody --arg f "$pkg" '{file: $f}')")"
  ok '%s is installed, the core restarts (rolled back by itself when it gives no answer in 45 s)…' "$(echo "$r" | jq -r .to)"
  local res; res="$(wait_applied "$before" 120)"
  if [[ "$res" == ok ]]; then api DELETE "/updates/packages/$pkg" >/dev/null 2>&1 || true; fi
  report_applied "$res" "$ver"
}

# directly (the core does not answer): unpack, check sha256, .prev (only if the current binary is sound), replacement, restart,
# rollback
apply_direct() {
  need_root
  local src="$1"
  mkdir -p "$STATE/updates"; TMP="$(mktemp -d "$STATE/updates/direct.XXXXXX")"
  tar -xzf "$src" -C "$TMP" || die 'the package does not unpack'
  [[ -f "$TMP/manifest.json" && -f "$TMP/cloudd" ]] || die 'there is no manifest.json or cloudd in the package'
  local want got; want="$(jq -r .cloudd_sha256 "$TMP/manifest.json")"; got="$(sha256sum "$TMP/cloudd" | cut -d' ' -f1)"
  [[ "$want" == "$got" ]] || die 'the package is damaged: the sha256 of the binary does not match'
  local arch; arch="$(jq -r '.arch // empty' "$TMP/manifest.json")"
  [[ -z "$arch" || "$arch" == "$(uname -m)"* ]] || die 'the package is for %s, and the host is %s' "$arch" "$(uname -m)"
  local ver; ver="$(jq -r .version "$TMP/manifest.json")"
  confirm 'Install AgentVerse OS %s directly (the core does not answer now)?' "$ver" || die 'cancelled'
  chmod 0755 "$TMP/cloudd"
  "$TMP/cloudd" --version >/dev/null || die 'the new cloudd does not start'
  if [[ -d "$TMP/store" && -d "$STATE/repo/store" ]]; then rsync -a --exclude compose.override.yaml --exclude login.yaml "$TMP/store/" "$STATE/repo/store/" 2>/dev/null || cp -r "$TMP/store/." "$STATE/repo/store/"; fi
  if [[ -f "$BIN" ]]; then
    if "$BIN" --version >/dev/null 2>&1; then cp -f "$BIN" "$BIN.prev"; else warn 'the current binary does not start — keeping it as %s.failed, and leaving the former %s.prev alone' "$BIN" "$BIN"; cp -f "$BIN" "$BIN.failed"; fi
  fi
  install -m 0755 "$TMP/cloudd" "$BIN.new" && mv -f "$BIN.new" "$BIN"
  systemctl restart cloudd
  if wait_core 45; then ok 'done: %s (installed directly; the window "Updates" learns of .prev by the file being there)' "$(ver_of)"; return 0; fi
  warn 'the core gave no answer in 45 s — rolling back to the former version'
  cp -f "$BIN" "$BIN.failed"
  [[ -f "$BIN.prev" ]] || die 'no %s.prev to roll back to: journalctl -u cloudd -n 100' "$BIN"
  install -m 0755 "$BIN.prev" "$BIN.new" && mv -f "$BIN.new" "$BIN"; systemctl restart cloudd
  if wait_core 45; then warn 'rolled back: %s; the broken binary is %s.failed' "$(ver_of)" "$BIN"; else die 'the core did not come up after the rollback either: journalctl -u cloudd -n 100'; fi
  return 1
}

do_package() {
  local src="$1"
  if [[ "$src" =~ ^https:// ]]; then
    mkdir -p "$STATE/updates" 2>/dev/null || true; TMP="$(mktemp -d "${STATE:-/tmp}/updates/dl.XXXXXX" 2>/dev/null || mktemp -d)"
    log 'downloading %s' "$src"; curl -fSL --progress-bar "$src" -o "$TMP/pkg.tar.gz" || die 'could not download it'; src="$TMP/pkg.tar.gz"
  elif [[ "$src" =~ ^http:// ]]; then die 'a package over http:// is not taken (one swapped on the way gets root on the server) — use https:// or a file'; fi
  [[ -f "$src" ]] || die 'package %s not found' "$src"
  if [[ -n "$SHA" ]]; then [[ "$(sha256sum "$src" | cut -d' ' -f1)" == "${SHA,,}" ]] || die 'the sha256 of the file is not that of --sha256'; fi
  if core_up; then log 'installing the package through the core'; apply_via_core "$src"; else log 'the core does not answer — installing the package directly'; apply_direct "$src"; fi
}

do_channel() {
  local url="$1"
  core_up || die 'the core does not answer at %s' "$API"
  log 'update channel: %s' "$url"
  local s; s="$(must PUT /updates/channel "$(jbody --arg u "$url" '{url: $u}')")"
  local err; err="$(echo "$s" | jq -r '.check_error // empty')"
  [[ -z "$err" ]] || die 'the channel is saved, but does not answer: %s' "$err"
  if [[ "$(echo "$s" | jq -r .available)" != true ]]; then ok '%s in the channel — yours is the latest, %s' "$(echo "$s" | jq -r '.latest.version // "?"')" "$(echo "$s" | jq -r .version)"; return 0; fi
  local ver; ver="$(echo "$s" | jq -r .latest.version)"
  ok '%s is available (now %s)' "$ver" "$(echo "$s" | jq -r .version)"
  confirm 'Download and install %s?' "$ver" || return 0
  install_from_channel "$ver"
}
install_from_channel() { # download the package from the channel through the core and install
  local ver="$1" before p r res
  before="$(api GET /status | jq -r '.version + " " + (.build // "dev")')"
  p="$(must POST /updates/download)"
  ok '%s downloaded (%s MB)' "$(echo "$p" | jq -r .file)" "$(( $(echo "$p" | jq -r .size) / 1048576 ))"
  r="$(must POST /updates/apply "$(jbody --arg f "$(echo "$p" | jq -r .file)" '{file: $f}')")"
  ok '%s is installed, the core restarts…' "$(echo "$r" | jq -r .to)"
  res="$(wait_applied "$before" 120)"
  [[ "$res" == ok ]] && { api DELETE "/updates/packages/$(echo "$p" | jq -r .file)" >/dev/null 2>&1 || true; }
  report_applied "$res" "$ver"
}

# ------------------------------------------------------------------------------------------ apps and components
do_apps() { # do_apps all|changed → code 1 if something was not updated
  core_up || { warn 'the core does not answer at %s — the apps are skipped' "$API"; return 1; }
  log 'apps of the catalog'
  local u names; u="$(must GET /updates)"
  if [[ "$1" == all ]]; then names="$(echo "$u" | jq -r '.apps[] | select(.in_catalog and (.has_update or (.floating_tags | length > 0))) | .name')"
  else names="$(echo "$u" | jq -r '.apps[] | select(.in_catalog and .has_update) | .name')"; fi
  [[ -n "$names" ]] || { ok 'nothing to update'; return 0; }
  echo "$(T 'updating: %s' "$(echo "$names" | tr '\n' ' ')")"
  local n fails=0 r
  for n in $names; do
    printf '  %s… ' "$n"
    if r="$(api POST "/apps/$n/update" "" 1200)"; then ok 'updated'; else warn 'error: %s' "$r"; fails=$((fails + 1)); fi
  done
  (( fails == 0 )) || { warn 'not updated: %s' "$fails"; return 1; }
}

do_components() { # do_components [project] → code 1 on an error or an unknown project
  core_up || { warn 'the core does not answer at %s — the components are skipped' "$API"; return 1; }
  log 'components (edge, Coder, Komodo, docker proxy)'
  local u list p fails=0; u="$(must GET /updates)"
  if [[ -n "${1:-}" ]]; then list="$1"
  else list="$(echo "$u" | jq -r --arg re "$KNOWN_COMPONENTS" '.components[] | select(.updatable and (.known // (.title | test($re)))) | .project')"; fi
  [[ -n "$list" ]] || { ok 'no components to update were found'; return 0; }
  for p in $list; do
    local title; title="$(echo "$u" | jq -r --arg p "$p" '.components[] | select(.project == $p) | .title')"
    [[ -n "$title" ]] || { warn 'component %s not found (projects: %s)' "$p" "$(echo "$u" | jq -r '[.components[].project] | join(", ")')"; fails=$((fails + 1)); continue; }
    [[ "$title" == Edge* ]] && warn 'an update of the edge makes Caddy anew — Desktop breaks off for a few seconds'
    printf '  %s (%s): pull && up -d…\n' "$title" "$p"
    local r; if r="$(api POST "/updates/components/$p" "" 1700)"; then
      local ch; ch="$(echo "$r" | jq -r '.changed | join(", ")')"
      if [[ -n "$ch" ]]; then ok '%s: updated %s' "$title" "$ch"; else ok '%s: up to date' "$title"; fi
    else warn "$title: $r"; fails=$((fails + 1)); fi
  done
  (( fails == 0 )) || return 1
}

do_catalog() {
  core_up || die 'the core does not answer at %s' "$API"
  log 'the Store catalog from upstream (Runtipi, Coolify, Umbrel)'
  must POST /updates/catalog '{"source":"all"}' >/dev/null
  local i; for i in $(seq 1 100); do
    sleep 3
    [[ "$(api GET /updates | jq -r .catalog.importing 2>/dev/null)" == true ]] || break
    (( i % 10 == 0 )) && echo "$(T '  importing (%s s)…' "$((i * 3))")"
  done
  must GET /updates | jq -r --arg m "$(T 'manifests')" --arg l "$(T 'last import')" --arg i "$(T 'imported')" --arg e "$(T 'error')" '.catalog | "\($m): \(.manifests); \($l): \(.last_import.at // "?") — \(if .last_import.ok then "\(.last_import.imported) \($i)" else "\($e): \(.last_import.error // "?")" end)"'
}

do_host() { # do_host [all] — host packages; Docker, Incus and Tailscale are held by default (updating them restarts services)
  need_root
  log 'packages of the host'
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -q
  local hold=() pkg
  if [[ "${1:-}" != all ]]; then
    for pkg in docker-ce docker-ce-cli docker-ce-rootless-extras containerd.io docker-compose-plugin docker-buildx-plugin incus incus-base incus-client tailscale; do dpkg -s "$pkg" >/dev/null 2>&1 && hold+=("$pkg"); done
    (( ${#hold[@]} )) && apt-mark hold "${hold[@]}" >/dev/null
  else
    warn 'Docker, Incus and Tailscale are updated too: a restart of docker.service restarts cloudd and breaks off what runs; tailscaled breaks the tunnel for a few seconds'
    if [[ "${SSH_CONNECTION:-}" =~ ^100\. ]]; then warn 'the SSH session goes through Tailscale — it may break off while tailscale is updated, the update goes on'; fi
  fi
  # --with-new-pkgs: an upgrade that needs a new dependency (a new kernel image behind linux-image-generic, the libraries a
  # new Incus build pulls in) is otherwise silently kept back — and with it the security fix it carries. Nothing is removed.
  apt-get -y -q -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold --with-new-pkgs upgrade
  (( ${#hold[@]} )) && apt-mark unhold "${hold[@]}" >/dev/null
  # after the holds are lifted: what is still kept back was not held by us
  local kept; kept="$(apt-get -s -q --with-new-pkgs upgrade 2>/dev/null | sed -n '/kept back/,/^[0-9]/p' | grep '^ ' | xargs || true)"
  [[ -n "$kept" ]] && warn 'not updated (other packages would have to go, or a phased rollout is under way): %s' "$kept"
  if have restic; then restic self-update >/dev/null 2>&1 || true; fi
  if [[ -f /var/run/reboot-required ]]; then warn 'the host asks for a reboot (the Linux kernel was updated): sudo reboot when it suits you'; else ok 'the packages of the host are up to date'; fi
  (( ${#hold[@]} )) && echo "$(T 'not updated (held): %s — to update them: sudo agentverse-update --host-all' "${hold[*]}")"
  return 0
}

do_rollback() {
  if core_up; then
    local u; u="$(must GET /updates)"
    [[ "$(echo "$u" | jq -r .system.can_rollback)" == true ]] || die 'there is no former version (no .prev)'
    local pv; pv="$(echo "$u" | jq -r '.system.prev_version // empty')"; [[ -n "$pv" ]] || pv="$("$BIN.prev" --version 2>/dev/null | awk '{print $2}' || echo '?')"
    confirm 'Put version %s back and restart the core?' "$pv" || die 'cancelled'
    local before; before="$(echo "$u" | jq -r '.system.version + " " + .system.build')"
    must POST /updates/rollback >/dev/null
    report_applied "$(wait_applied "$before" 120)" "$pv"
  else
    need_root
    [[ -f "$BIN.prev" ]] || die 'the core does not answer and there is no %s.prev — install again from a package: sudo %s <package.tar.gz>' "$BIN" "$0"
    confirm 'The core does not answer. Put %s.prev back and restart it?' "$BIN" || die 'cancelled'
    cp -f "$BIN" "$BIN.failed"; install -m 0755 "$BIN.prev" "$BIN.new" && mv -f "$BIN.new" "$BIN"; systemctl restart cloudd
    if wait_core 60; then ok 'rolled back: %s' "$(ver_of)"; else die 'the core did not come up: journalctl -u cloudd -n 100'; fi
  fi
}

do_all() { # for cron: sudo agentverse-update --all --yes
  local rc=0
  if core_up && [[ -n "$(api GET /updates | jq -r '.system.channel_url // empty')" ]]; then
    local c=0; do_check || c=$?
    case "$c" in
      0) local ver; ver="$(api GET /updates | jq -r '.system.latest.version // "?"')"; if confirm 'Install %s?' "$ver"; then install_from_channel "$ver" || rc=1; wait_core 60 || true; fi ;;
      2) warn 'the channel is out of reach — going on with the rest'; rc=1 ;;
    esac
  fi
  do_apps changed || rc=1
  do_components || rc=1
  do_host || rc=1
  return $rc
}

# --------------------------------------------------------------------------------------------------------
# parsing
ACTION=status; ARG=""
while [[ $# -gt 0 ]]; do case "$1" in
  --yes|-y) YES=1 ;;
  --sha256) SHA="${2:?hex}"; shift ;;
  --status) ACTION=status ;;
  --check) ACTION=check ;;
  --channel) ACTION=channel; ARG="${2:?the URL of a channel}"; shift ;;
  --apps) ACTION=apps; ARG=changed ;;
  --apps-all) ACTION=apps; ARG=all ;;
  --components) ACTION=components; if [[ -n "${2:-}" && "${2:0:1}" != - ]]; then ARG="$2"; shift; fi ;;
  --catalog) ACTION=catalog ;;
  --host) ACTION=host; ARG="" ;;
  --host-all) ACTION=host; ARG=all ;;
  --rollback) ACTION=rollback ;;
  --all) ACTION=all ;;
  -h|--help|help) usage; exit 0 ;;
  -*) usage; die 'unknown flag %s' "$1" ;;
  *) ACTION=package; ARG="$1" ;;
esac; shift; done

case "$ACTION" in
  status) do_status ;;
  check) do_check ;;
  channel) do_channel "$ARG" ;;
  package) do_package "$ARG" ;;
  apps) do_apps "$ARG" ;;
  components) do_components "$ARG" ;;
  catalog) do_catalog ;;
  host) do_host "$ARG" ;;
  rollback) do_rollback ;;
  all) do_all ;;
esac
