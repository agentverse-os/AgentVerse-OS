#!/usr/bin/env bash
# Shell tests of the bootstrap/install.sh functions with a tailscale shim (tests/shell/tailscale). Touches nothing on
# the system: the functions are extracted from install.sh without calling main (the `main "$@"` line is cut out),
# ENV_FILE is replaced with a temporary file, every case runs in a separate bash process — install.sh has set -euo
# pipefail and trap ERR in effect, and they must not break the run itself. External dependencies: bash ≥ 4.4, jq,
# coreutils (timeout, date, mktemp, stat), hostname.
#
#   tests/shell/install_functions_test.sh               # all checks; code 0 — all passed
#   VERBOSE=1 tests/shell/install_functions_test.sh     # print the output of every case
#   ONLY=resolve tests/shell/install_functions_test.sh  # one section: to_secs | env_set | ts_shim | authorize | dns_https | resolve | komodo
# Checks marked "(extra)" go beyond the task; their failure is a reason to look, not a blocker.
export AGENTVERSE_LANG=en   # the texts are read in one language, whatever the machine speaks
set -uo pipefail
TESTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$TESTS_DIR/../.." && pwd)"
INSTALL_SH="$REPO/bootstrap/install.sh"
SHIM="$TESTS_DIR/tailscale"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/install-fn-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
FUNCS="$WORK/install_functions.sh"
FAKE="$WORK/ts"
ENVF="$WORK/cloudd.env"
AUTH_URL="https://login.tailscale.com/a/test"
TS_NAME="box.tail1234.ts.net"

[[ -f "$INSTALL_SH" ]] || { echo "no $INSTALL_SH" >&2; exit 2; }
[[ -x "$SHIM" ]] || { echo "the shim $SHIM is not executable" >&2; exit 2; }
command -v jq >/dev/null || { echo "jq is needed" >&2; exit 2; }

# ---------------------------------------------------------------------------------------------- function
# extraction
sed -e '/^main "\$@"$/d' -e "s#^\. \"\$HERE/i18n.sh\"#. \"$REPO/bootstrap/i18n.sh\"#" "$INSTALL_SH" > "$FUNCS"
grep -q '^main "\$@"$' "$FUNCS" && { echo "could not cut the call of main out of install.sh" >&2; exit 2; }
grep -q '^main()' "$FUNCS" || { echo "install.sh has no main() — the test is out of date" >&2; exit 2; }

# Prelude of every case: the shim ahead in PATH, the shim state in $FAKE, the install.sh functions,
# ENV_FILE/TTY/TAILSCALE_WAIT replaced.
cat > "$WORK/prelude.sh" <<EOF
export PATH="$TESTS_DIR:\$PATH"
export TS_FAKE_DIR="$FAKE"
source "$FUNCS"
ENV_FILE="$ENVF"
TTY=0
TAILSCALE_WAIT=15m
EOF

# -------------------------------------------------------------------------------------------------------
# harness
PASS=0 FAIL=0 SKIP=0; FAILED=()
OUT="" RC=0 ELAPSED=0 CASE_ENV=() SECTION=""
fake_reset() { rm -rf "$FAKE" "$ENVF"; mkdir -p "$FAKE"; }
fake_state() { echo "$1" > "$FAKE/state"; }
section()    { SECTION="$1"; printf '\n== %s\n' "$1"; }
want()       { [[ -z "${ONLY:-}" || "$ONLY" == "$1" ]]; }
# run_case <snippet> — run the snippet after the prelude in a separate bash; the result in OUT (stdout+stderr), RC,
# ELAPSED. Environment variables for the case — via CASE_ENV=(K=V …) before the call (reset afterwards).
run_case() {
  local t0; t0=$(date +%s)
  OUT="$(env -u EDGE_HOST -u TAILSCALE_AUTH_KEY -u TAILSCALE_HOSTNAME -u TAILSCALE_WAIT -u NONINTERACTIVE -u LOG \
           ${CASE_ENV[@]+"${CASE_ENV[@]}"} bash -c "source '$WORK/prelude.sh'"$'\n'"$1" 2>&1)"; RC=$?
  ELAPSED=$(( $(date +%s) - t0 ))
  CASE_ENV=()
  [[ -n "${VERBOSE:-}" ]] && printf -- '--- rc=%s · %s s\n%s\n---\n' "$RC" "$ELAPSED" "$OUT"
  return 0
}
# conditions for check — work with OUT/RC/ELAPSED of the last
# run_case
contains()   { [[ "$OUT" == *"$1"* ]]; }
matches()    { [[ "$OUT" == $1 ]]; }             # glob; "*" covers line breaks too
out_is()     { [[ "$OUT" == "$1" ]]; }
rc_is()      { [[ "$RC" == "$1" ]]; }
rc_contains(){ [[ "$RC" == "$1" && "$OUT" == *"$2"* ]]; }
faster()     { (( ELAPSED < $1 )); }
elapsed_in() { (( ELAPSED >= $1 && ELAPSED < $2 )); }
calls_match(){ grep -qE -- "$1" "$FAKE/calls.log" 2>/dev/null; }   # the shim call log
check() { # check <description> <condition…>
  local what="$1"; shift
  if "$@"; then PASS=$((PASS+1)); printf '  ok    %s\n' "$what"
  else
    FAIL=$((FAIL+1)); FAILED+=("[$SECTION] $what")
    printf '  FAIL  %s\n' "$what"
    [[ -n "${VERBOSE:-}" ]] || printf '        rc=%s · %s s · output:\n%s\n' "$RC" "$ELAPSED" "$(sed 's/^/        | /' <<<"$OUT")"
  fi
}
skip() { SKIP=$((SKIP+1)); printf '  skip  %s\n' "$1"; }

# ======================================================================================================== to_secs
if want to_secs; then
section "to_secs: a duration → seconds"
run_case 'to_secs 15m'; check "15m → 900"  out_is 900
run_case 'to_secs 90s'; check "90s → 90"   out_is 90
run_case 'to_secs 2h';  check "2h → 7200"  out_is 7200
run_case 'to_secs 0';   check "0 → 0"      out_is 0
fi

# ======================================================================================================== env_set
if want env_set; then
section "env_set: replace or add a key in an env file"
fake_reset
run_case 'printf "A=1\nB=2\n" > "$ENV_FILE"; env_set "$ENV_FILE" A 9; cat "$ENV_FILE"'
check "replaced: A=1 → A=9, B=2 beside it stays" out_is $'A=9\nB=2'
run_case 'printf "A=1\n" > "$ENV_FILE"; env_set "$ENV_FILE" C 3; cat "$ENV_FILE"'
check "added: a new key goes to the end" out_is $'A=1\nC=3'
run_case 'printf "CLOUDD_EDGE_HOST=old\n" > "$ENV_FILE"; env_set "$ENV_FILE" CLOUDD_EDGE new; cat "$ENV_FILE"'
check "a key that begins another: env_set CLOUDD_EDGE leaves CLOUDD_EDGE_HOST alone" out_is $'CLOUDD_EDGE_HOST=old\nCLOUDD_EDGE=new'
run_case 'printf "CLOUDD_EDGE_ALT_HOSTS=1.2.3.4\nCLOUDD_EDGE_HOST=x\n" > "$ENV_FILE"; env_set "$ENV_FILE" CLOUDD_EDGE_HOST z; cat "$ENV_FILE"'
check "a key that begins another: env_set CLOUDD_EDGE_HOST leaves CLOUDD_EDGE_ALT_HOSTS alone" out_is $'CLOUDD_EDGE_ALT_HOSTS=1.2.3.4\nCLOUDD_EDGE_HOST=z'
run_case 'rm -f "$ENV_FILE"; env_set "$ENV_FILE" K V; cat "$ENV_FILE"; stat -c %a "$ENV_FILE"'
check "no file: it is made with the mode 0600" out_is $'K=V\n600'
run_case 'printf "A=1\nB=2\nA=1\n" > "$ENV_FILE"; env_set "$ENV_FILE" A 7; cat "$ENV_FILE"; echo "get=$(env_get A "$ENV_FILE")"'
check "a repeated key: the copies become one line A=, env_get reads it" out_is $'A=7\nB=2\nget=7'
run_case 'printf "A=1\nB=2\nA=2\n" > "$ENV_FILE"; echo "get=$(env_get A "$ENV_FILE")"'
check "a repeated key before env_set: env_get reads the last line — as systemd does" out_is 'get=2'
run_case 'printf "K=old\n" > "$ENV_FILE"; env_set "$ENV_FILE" K "a&b"; cat "$ENV_FILE"'
check "(extra) a value with an & is written as it is" out_is 'K=a&b'
run_case 'printf "K=old\n" > "$ENV_FILE"; env_set "$ENV_FILE" K "a|b"; cat "$ENV_FILE"'
check "(extra) a value with a | is written as it is" out_is 'K=a|b'
fi

# ======================================================================================================== ts_* on the
# shim
if want ts_shim; then
section "ts_state/ts_dnsname/ts_https/ts_magicdns/ts_ipv4/ts_authurl on the shim"
fake_reset
run_case 'echo "ver=$(tailscale version | head -1) state=$(ts_state) dns=[$(ts_dnsname)] https=$(ts_https) magic=$(ts_magicdns) ip=[$(ts_ipv4)] url=$(ts_authurl)"'
check "the shim is the first in PATH (version 1.100.0)" contains "ver=1.100.0"
check "no file state: ts_state → NeedsLogin"            contains "state=NeedsLogin"
check "NeedsLogin: ts_dnsname is empty"                 contains "dns=[]"
check "no file https: ts_https → false"                 contains "https=false"
check "no file magic: ts_magicdns → false"              contains "magic=false"
check "NeedsLogin: ts_ipv4 is empty"                    contains "ip=[]"
check "NeedsLogin: ts_authurl → the link"               contains "url=$AUTH_URL"
fake_state Running; touch "$FAKE/https" "$FAKE/magic"
run_case 'echo "state=$(ts_state) dns=[$(ts_dnsname)] https=$(ts_https) magic=$(ts_magicdns) ip=[$(ts_ipv4)] url=[$(ts_authurl)]"'
check "state=Running: ts_state → Running"               contains "state=Running"
check "Running: ts_dnsname without the dot at the end"  contains "dns=[$TS_NAME]"
check "the file https: ts_https → true"                 contains "https=true"
check "the file magic: ts_magicdns → true"              contains "magic=true"
check "Running: ts_ipv4 → 100.100.1.2 (IPv6 left out)"  contains "ip=[100.100.1.2]"
check "Running: ts_authurl is empty"                    contains "url=[]"
fake_reset; fake_state Stopped
run_case 'echo "state=$(ts_state)"'
check "state=Stopped: ts_state → Stopped"               contains "state=Stopped"
run_case 'PATH=/usr/bin:/bin; echo "state=$(ts_state) https=$(ts_https)"'
check "tailscale is unreachable: ts_json → {} → NoState/false, no failure" contains "state=NoState https=false"
fi

# ======================================================================================================== ts_authorize
if want authorize; then
section "ts_authorize: the link for the authorization and the wait for it"
fake_reset; echo 2 > "$FAKE/auth_after"
run_case 'TTY=1; TAILSCALE_WAIT=6s; rc=0; ts_authorize || rc=$?; echo "state_after=$(ts_state)"; exit $rc'
check "TTY=1, wait 6s, confirmed in 2 s → code 0"                   rc_is 0
check "  the output says that the node is authorized"               contains "the node is authorized"
check "  the link is in the output"                                 contains "$AUTH_URL"
check "  the name and the IP of the node are in the report"         contains "$TS_NAME (100.100.1.2)"
check "  the state of the shim is Running now"                      contains "state_after=Running"
check "  it waited for the word (≥ 2 s), but less than the limit (< 6 s)" elapsed_in 2 6
check "  up was called with --qr and --timeout 6s (no flags of a user)" calls_match '^up --qr --timeout 6s$'
check "  after the sign-in the prefs go through set --accept-dns"   calls_match '^set --accept-dns=true$'

fake_reset
run_case 'TTY=1; TAILSCALE_WAIT=3s; rc=0; ts_authorize || rc=$?; exit $rc'
check "TTY=1, wait 3s, not confirmed → code 1"                      rc_is 1
check "  a warning that it was not finished"                        contains "was not finished"
check "  a hint how to connect later (the step tailscale, the wizard)" matches "*connect Tailscale later*first-run wizard*tailscale*"
check "  it waited to the limit (≥ 3 s) and left (< 15 s)"          elapsed_in 3 15

fake_reset
run_case 'TTY=0; TAILSCALE_WAIT=15m; rc=0; ts_authorize || rc=$?; exit $rc'
check "TTY=0 → code 1"                                              rc_is 1
check "  quickly (< 30 s)"                                          faster 30
check "  the link $AUTH_URL is in the output"                       contains "$AUTH_URL"
check "  it says that the node is not authorized"                   contains "the node is not authorized"
check "  up was called with --timeout 6s (no login: it would reset the profile)" calls_match '^up --timeout 6s$'
check "  (login was not called)"                                    bash -c "! grep -q '^login' '$FAKE/calls.log'"

fake_reset
run_case 'TTY=1; TAILSCALE_WAIT=0; rc=0; ts_authorize || rc=$?; exit $rc'
check "TTY=1, TAILSCALE_WAIT=0 → no wait: code 1"                   rc_is 1
check "  the link is in the output"                                 contains "$AUTH_URL"
check "  quickly (< 10 s)"                                          faster 10

fake_reset; fake_state Stopped
run_case 'TTY=0; rc=0; ts_authorize || rc=$?; exit $rc'
check "(extra) Stopped → it is switched on: code 0, \"Tailscale is on\"" rc_contains 0 "Tailscale is on"

fake_reset
CASE_ENV=(TAILSCALE_AUTH_KEY=tskey-auth-test TAILSCALE_HOSTNAME=srv1)
run_case 'TTY=0; rc=0; ts_authorize || rc=$?; exit $rc'
check "(extra) TAILSCALE_AUTH_KEY → code 0, \"authorized with the key\"" rc_contains 0 "authorized with the key"
check "  up got --auth-key and no other flags"                      calls_match '^up --auth-key=tskey-auth-test --timeout 2m$'
check "  the name of the node is set with set --hostname"           calls_match '^set --hostname=srv1$'
fi

# ======================================================================================================== ts_wait_dns_https
if want dns_https; then
section "ts_wait_dns_https: MagicDNS and HTTPS Certificates"
fake_reset; fake_state Running
run_case 'TTY=0; rc=0; ts_wait_dns_https || rc=$?; exit $rc'
check "TTY=0 with no magic/https → code 1"                          rc_is 1
check "  a hint about the admin console (login.tailscale.com/admin/dns)" contains "login.tailscale.com/admin/dns"
check "  both settings are named"                                   matches "*MagicDNS*HTTPS Certificates*"
check "  no wait (< 5 s)"                                           faster 5

fake_reset; fake_state Running; touch "$FAKE/magic"
run_case 'TTY=0; rc=0; ts_wait_dns_https || rc=$?; exit $rc'
check "magic alone → code 1, HTTPS Certificates is named"           rc_contains 1 "HTTPS Certificates"

fake_reset; fake_state Running; touch "$FAKE/magic" "$FAKE/https"
run_case 'TTY=0; rc=0; ts_wait_dns_https || rc=$?; exit $rc'
check "both files → code 0"                                         rc_is 0
check "  they are on, with the name of the node"                    matches "*are on*$TS_NAME*"

fake_reset; fake_state Running
run_case '( sleep 1; touch "$TS_FAKE_DIR/magic" "$TS_FAKE_DIR/https" ) & TTY=1; TAILSCALE_WAIT=20s; rc=0; ts_wait_dns_https || rc=$?; wait; exit $rc'
check "(extra) TTY=1: they were switched on during the wait → code 0" rc_is 0
check "  within one round of asking (< 12 s)"                       faster 12
fi

# ======================================================================================================== resolve_edge_host
if want resolve; then
section "resolve_edge_host: an explicit EDGE_HOST → the Tailscale name → CLOUDD_EDGE_HOST of the env file → the IPv4 of the host"
# The name choice logic is checked via `|| rc=$?` (set -e inside the function is off then), and the return code — separately:
# in install.sh the function is called directly under set -e (step_tailscale/coder/cloudd/verify), and a non-zero code = the
# install aborts.
R='rc=0; resolve_edge_host || rc=$?; echo "EDGE_HOST=$EDGE_HOST TLS_INTERNAL=$TLS_INTERNAL rc=$rc"'
D='resolve_edge_host; echo "direct EDGE_HOST=$EDGE_HOST TLS_INTERNAL=$TLS_INTERNAL"'   # as in step_*: directly under set -e

fake_reset; fake_state Running; touch "$FAKE/magic" "$FAKE/https"; echo "CLOUDD_EDGE_HOST=old.tail1.ts.net" > "$ENVF"
CASE_ENV=(EDGE_HOST=my.example.com); run_case "$R"
check "an explicit EDGE_HOST (of the environment) goes before the Tailscale name and the env file" contains "EDGE_HOST=my.example.com "
check "  not *.ts.net → TLS_INTERNAL=true"                          contains "TLS_INTERNAL=true"
check "  (the exit code) the function returned 0"                         contains "rc=0"
CASE_ENV=(EDGE_HOST=custom.tail99.ts.net); run_case "$R"
check "an explicit EDGE_HOST *.ts.net → TLS_INTERNAL=false"              contains "EDGE_HOST=custom.tail99.ts.net TLS_INTERNAL=false"
check "  (the exit code) the function returned 0"                         contains "rc=0"
run_case 'EDGE_HOST_EXPLICIT=192.168.1.10; '"$R"
check "an explicit IPv4 → TLS_INTERNAL=true"                             contains "EDGE_HOST=192.168.1.10 TLS_INTERNAL=true"
check "  (the exit code) the function returned 0"                         contains "rc=0"

fake_reset; fake_state Running; touch "$FAKE/magic" "$FAKE/https"; echo "CLOUDD_EDGE_HOST=10.0.0.5" > "$ENVF"
run_case "$R"
check "Running+magic+https → the Tailscale name, not the old CLOUDD_EDGE_HOST" contains "EDGE_HOST=$TS_NAME "
check "  the Tailscale name → TLS_INTERNAL=false"                       contains "TLS_INTERNAL=false"
check "  (the exit code) the function returned 0"                         contains "rc=0"

fake_reset; fake_state Running; touch "$FAKE/magic"; echo "CLOUDD_EDGE_HOST=10.0.0.5" > "$ENVF"
run_case "$R"
check "Running without https → the CLOUDD_EDGE_HOST the env file has" contains "EDGE_HOST=10.0.0.5 TLS_INTERNAL=true"
check "  (the exit code) the function returned 0"                         contains "rc=0"
fake_reset; fake_state Running; touch "$FAKE/https"; echo "CLOUDD_EDGE_HOST=10.0.0.5" > "$ENVF"
run_case "$R"
check "Running without magic → the CLOUDD_EDGE_HOST the env file has" contains "EDGE_HOST=10.0.0.5 TLS_INTERNAL=true"

fake_reset; echo "CLOUDD_EDGE_HOST=$TS_NAME" > "$ENVF"
run_case "$R"
check "NeedsLogin, a *.ts.net name in the env file (chosen in the wizard before) → that one is taken" contains "EDGE_HOST=$TS_NAME "
check "  and TLS_INTERNAL=false"                                    contains "TLS_INTERNAL=false"
check "  (the exit code) the function returned 0"                         contains "rc=0"

fake_reset
LAN_IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
run_case "$R"
if [[ -n "$LAN_IP" ]]; then
  check "nothing there (a first installation, no env file yet) → the IPv4 of the host ($LAN_IP), TLS_INTERNAL=true" contains "EDGE_HOST=$LAN_IP TLS_INTERNAL=true"
  check "  it is an IPv4"                                              bash -c "[[ '$LAN_IP' =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ ]]"
  check "  (the exit code) the function returned 0"                        contains "rc=0"
else
  skip "the IPv4 of the host: hostname -I gave nothing on this machine — of the branch lan_ip only die is checked"
  check "nothing there and no IP to be found → die with \"set EDGE_HOST\", code 1" rc_contains 1 "set EDGE_HOST"
fi
run_case 'lan_ip() { echo; }; '"$R"
check "lan_ip is empty → die with \"set EDGE_HOST\", code 1"          rc_contains 1 "set EDGE_HOST"

# A direct call under set -e — exactly how the function is called in
# step_tailscale/coder/cloudd/verify.
fake_reset; fake_state Running; touch "$FAKE/magic" "$FAKE/https"; echo "CLOUDD_EDGE_HOST=old.example.com" > "$ENVF"
run_case "$D"
check "a direct call under set -e: a name of their own in the env file stays, the script goes on"     rc_contains 0 "direct EDGE_HOST=old.example.com"
fake_reset; fake_state Running; touch "$FAKE/magic" "$FAKE/https"; echo "CLOUDD_EDGE_HOST=oldname.tail1234.ts.net" > "$ENVF"
run_case "$D"
check "a direct call under set -e: an outdated *.ts.net name → the new name of the node"           rc_contains 0 "direct EDGE_HOST=$TS_NAME"
fake_reset; echo "CLOUDD_EDGE_HOST=10.0.0.5" > "$ENVF"
run_case "$D"
check "a direct call under set -e: an IPv4 of the env file → the script goes on"              rc_contains 0 "direct EDGE_HOST=10.0.0.5"
fake_reset
run_case "$D"
check "a direct call under set -e: a first installation with no env file → the script goes on"  rc_contains 0 "direct EDGE_HOST="
fi

# ========================================================================================================= komodo
if want komodo; then
section "komodo: the installer's agent without the variables of the panel"
# a fake docker: one container of the agent whose environment is $AGENT_ENV (entries separated by blanks)
FAKE_DOCKER='docker() { case "$1" in ps) [[ -n "${AGENT_ENV:-}" ]] && echo abc123;; inspect) printf "%s\n" $AGENT_ENV;; esac; return 0; }'
CASE_ENV=(AGENT_ENV="PATH=/usr/bin PERIPHERY_CORE_ADDRESS=ws://core:9120 PERIPHERY_PRIVATE_KEY=file:/config/keys/periphery.key PERIPHERY_NOTE=KOMODO_X=1 TZ=Etc/UTC")
run_case "$FAKE_DOCKER"$'\n''komodo_agent_panel_vars; echo "rc=$?"'
check "the agent has only variables of its own → nothing is named"                         out_is "rc=0"
CASE_ENV=(AGENT_ENV="PATH=/usr/bin KOMODO_JWT_SECRET=invented-jwt KOMODO_DATABASE_PASSWORD=invented-db KOMODO_JWT_SECRET=again PERIPHERY_ROOT_DIRECTORY=/etc/komodo XKOMODO_Y=1")
run_case "$FAKE_DOCKER"$'\n''komodo_agent_panel_vars'
check "the variables of the panel are named, each once, without the values"          out_is $'KOMODO_DATABASE_PASSWORD\nKOMODO_JWT_SECRET'
run_case "$FAKE_DOCKER"$'\n''komodo_agent_panel_vars; echo "rc=$?"'
check "no agent (the project is not up yet) → nothing is named, no error"            out_is "rc=0"
fi

# ========================================================================================================
# summary
printf '\n== result: %d ok, %d FAIL, %d skip\n' "$PASS" "$FAIL" "$SKIP"
if (( FAIL )); then printf '  failed:\n'; printf '   - %s\n' "${FAILED[@]}"; exit 1; fi
