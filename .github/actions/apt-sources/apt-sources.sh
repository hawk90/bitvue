#!/usr/bin/env bash
# Prepare apt on a GitHub-hosted Ubuntu runner and run `apt-get update` (#725).
#
# Two runner faults have failed `apt-get install` with no change on our side:
#   - 2026-11-27: packages.microsoft.com answered 403, and one failing source fails the whole update.
#     Nothing we install comes from it, so its list is removed.
#   - 2026-12-10: the runner had no Ubuntu archive source at all; update fetched only the Microsoft
#     repo and `libdav1d-dev` was "Unable to locate". When no Ubuntu archive shows up in
#     `apt-cache policy` after an update, the archive is added and update runs again.
#
# The archive is recognised by its Release file (`o=Ubuntu` on a `release` line), not by its
# URL: GitHub's images list it as `mirror+file:/etc/apt/apt-mirrors.txt`, so `apt-cache policy`
# never shows archive.ubuntu.com there (the first version matched the URL and added the archive on
# every healthy runner, seen in #726's own CI).
#
# Overridable for the self-test (apt-sources.test.sh): APT_ETC, SUDO, APT_GET, APT_CACHE, OS_RELEASE.
set -euo pipefail

APT_ETC=${APT_ETC:-/etc/apt}
SUDO=${SUDO-sudo}
APT_GET=${APT_GET:-apt-get}
APT_CACHE=${APT_CACHE:-apt-cache}
OS_RELEASE=${OS_RELEASE:-/etc/os-release}
FALLBACK_LIST="$APT_ETC/sources.list.d/bitvue-ubuntu-archive.sources"
UBUNTU_ARCHIVE_RE='^ +release .*\bo=Ubuntu,'

update() {
  local attempt
  for attempt in 1 2 3; do
    if $SUDO "$APT_GET" update -o Acquire::Retries=3; then
      return 0
    fi
    echo "apt-get update failed (attempt $attempt)" >&2
    sleep "${APT_RETRY_SLEEP:-10}"
  done
  return 1
}

has_ubuntu_archive() {
  # Read the whole output first: `apt-cache policy | grep -q` under pipefail fails when grep exits
  # early and apt-cache gets SIGPIPE on a long policy, which would read as "no archive".
  local policy
  policy=$("$APT_CACHE" policy)
  grep -Eq "$UBUNTU_ARCHIVE_RE" <<< "$policy"
}

# shellcheck disable=SC2013 # file names, one per line
for list in $(grep -lsE 'packages\.microsoft\.com' "$APT_ETC"/sources.list.d/* || true); do
  echo "removing $list (packages.microsoft.com is not used here)"
  $SUDO rm -f "$list"
done

update

if ! has_ubuntu_archive; then
  # shellcheck disable=SC1090
  codename=$(. "$OS_RELEASE" && echo "${VERSION_CODENAME:?no VERSION_CODENAME in $OS_RELEASE}")
  echo "::warning::no Ubuntu archive in apt sources; adding $FALLBACK_LIST for $codename"
  echo "::group::apt-cache policy before the fallback"
  "$APT_CACHE" policy || true
  echo "::endgroup::"
  $SUDO tee "$FALLBACK_LIST" > /dev/null <<SOURCES
Types: deb
URIs: http://azure.archive.ubuntu.com/ubuntu/
Suites: $codename $codename-updates $codename-backports $codename-security
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
SOURCES
  update
  if ! has_ubuntu_archive; then
    echo "::error::still no Ubuntu archive in apt sources after adding $FALLBACK_LIST" >&2
    exit 1
  fi
fi
