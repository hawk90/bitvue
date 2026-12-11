#!/usr/bin/env bash
# Self-test for apt-sources.sh with stub apt-get / apt-cache (no root, no network). Run: bash apt-sources.test.sh
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
fails=0

# run <name> <policy-before> <policy-after-fallback> <update-failures-before-success>
# Prints the script's exit code, apt-get update count and whether the fallback list was written.
run() {
  shift # name, for reading the calls only
  local tmp; tmp=$(mktemp -d)
  mkdir -p "$tmp/etc/sources.list.d" "$tmp/bin"
  echo 'deb https://packages.microsoft.com/ubuntu/26.04/prod resolute main' > "$tmp/etc/sources.list.d/microsoft-prod.list"
  echo 'Types: deb' > "$tmp/etc/sources.list.d/ubuntu.sources"
  printf 'VERSION_CODENAME=resolute\n' > "$tmp/os-release"
  printf '%s' "$1" > "$tmp/policy-before"; printf '%s' "$2" > "$tmp/policy-after"
  echo "$3" > "$tmp/fail-left"
  cat > "$tmp/bin/apt-get" <<STUB
#!/usr/bin/env bash
echo x >> "$tmp/updates"
left=\$(cat "$tmp/fail-left"); if [ "\$left" -gt 0 ]; then echo \$((left-1)) > "$tmp/fail-left"; exit 100; fi
STUB
  cat > "$tmp/bin/apt-cache" <<STUB
#!/usr/bin/env bash
if [ -f "$tmp/etc/sources.list.d/bitvue-ubuntu-archive.sources" ]; then cat "$tmp/policy-after"; else cat "$tmp/policy-before"; fi
STUB
  chmod +x "$tmp/bin/"*
  APT_ETC="$tmp/etc" SUDO="" APT_GET="$tmp/bin/apt-get" APT_CACHE="$tmp/bin/apt-cache" OS_RELEASE="$tmp/os-release" \
    APT_RETRY_SLEEP=0 bash "$here/apt-sources.sh" > "$tmp/out" 2>&1
  local rc=$?
  local updates; updates=$(wc -l < "$tmp/updates" 2>/dev/null | tr -d ' ')
  local fallback=no; [ -f "$tmp/etc/sources.list.d/bitvue-ubuntu-archive.sources" ] && fallback=yes
  local ms=kept; [ -f "$tmp/etc/sources.list.d/microsoft-prod.list" ] || ms=removed
  local suites=""; [ "$fallback" = yes ] && suites=$(grep '^Suites:' "$tmp/etc/sources.list.d/bitvue-ubuntu-archive.sources")
  echo "rc=$rc updates=${updates:-0} fallback=$fallback ms=$ms${suites:+ $suites}"
  rm -rf "$tmp"
}

expect() {
  local name=$1 want=$2 got=$3
  if [ "$got" = "$want" ]; then echo "ok   $name"; else echo "FAIL $name: want '$want' got '$got'"; fails=$((fails+1)); fi
}

# `apt-cache policy` as GitHub's Ubuntu images print it: the archive is a mirror list, so its URL
# never appears, only its Release fields (o=Ubuntu).
MS=$' 500 https://packages.microsoft.com/ubuntu/26.04/prod resolute/main amd64 Packages\n     release o=microsoft-ubuntu-resolute-prod resolute,a=resolute,n=resolute,l=microsoft-ubuntu-resolute-prod resolute,c=main,b=amd64\n     origin packages.microsoft.com'
ARCHIVE=$'Package files:\n 100 /var/lib/dpkg/status\n     release a=now\n'"$MS"$'\n 500 mirror+file:/etc/apt/apt-mirrors.txt resolute/main amd64 Packages\n     release v=26.04,o=Ubuntu,a=resolute,n=resolute,l=Ubuntu,c=main,b=amd64'
MSONLY=$'Package files:\n 100 /var/lib/dpkg/status\n     release a=now\n'"$MS"

expect "archive present as a mirror list (GitHub images): one update, no fallback, Microsoft list removed" \
  "rc=0 updates=1 fallback=no ms=removed" "$(run a "$ARCHIVE" "$ARCHIVE" 0)"
expect "archive missing (2026-12-10): fallback added for the codename, update again" \
  "rc=0 updates=2 fallback=yes ms=removed Suites: resolute resolute-updates resolute-backports resolute-security" \
  "$(run b "$MSONLY" "$ARCHIVE" 0)"
expect "archive still missing after fallback: fail" \
  "rc=1 updates=2 fallback=yes ms=removed Suites: resolute resolute-updates resolute-backports resolute-security" \
  "$(run c "$MSONLY" "$MSONLY" 0)"
# A real `apt-cache policy` is long; a `| grep -q` check under pipefail reads it as "no archive"
# when grep exits early and apt-cache gets SIGPIPE.
LONG="$ARCHIVE"$'\n'"$(seq -f ' 500 http://example.invalid/%g resolute/main amd64 Packages' 1 20000)"
expect "archive first in a long policy: no fallback" \
  "rc=0 updates=1 fallback=no ms=removed" "$(run f "$LONG" "$LONG" 0)"
expect "update fails twice then succeeds: retried" \
  "rc=0 updates=3 fallback=no ms=removed" "$(run d "$ARCHIVE" "$ARCHIVE" 2)"
expect "update fails three times: fail" \
  "rc=1 updates=3 fallback=no ms=removed" "$(run e "$ARCHIVE" "$ARCHIVE" 3)"

if [ "$fails" -ne 0 ]; then echo "$fails failed"; exit 1; fi
echo "all passed"
