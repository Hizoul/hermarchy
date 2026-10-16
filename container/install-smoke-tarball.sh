#!/usr/bin/env bash
# E5.8 leg (a): tarball install smoke. Runs INSIDE the dev image (invoked by
# `container/run.sh install-smoke`, which runs `pkgbuild` first so dist/ holds
# the E5.3 archive).
#
#   input : dist/rusty-hermes-desktop-<ver>-linux-x86_64.tar.gz  (E5.3)
#   steps : install into a temp prefix ($T/usr) -> ldd -> offscreen --selftest
#           -> desktop-file-validate on the installed .desktop
#           -> uninstall by manifest -> assert the prefix is empty
#           -> assert nothing was written outside $T (HOME, XDG, TMPDIR)
#
# Every leg runs with HOME, XDG_CONFIG_HOME, XDG_STATE_HOME and TMPDIR pointed
# into a fresh temp root. The real HOME and the host /usr are never touched.
set -euo pipefail
cd /work

fail() { echo "install-smoke(tarball): $*" >&2; exit 1; }

archives=$(ls /work/dist/rusty-hermes-desktop-*-linux-x86_64.tar.gz 2>/dev/null || true)
[ "$(printf '%s\n' "$archives" | grep -c .)" = 1 ] \
  || fail "expected exactly one E5.3 tarball in dist/ (run container/run.sh tarball)"
archive=$archives

orig_home=${HOME:-}
T=$(mktemp -d /tmp/install-smoke-tarball.XXXXXX)
trap 'rm -rf "$T"' EXIT
export HOME="$T/home" XDG_CONFIG_HOME="$T/config" XDG_STATE_HOME="$T/state" TMPDIR="$T/tmp"
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME" "$TMPDIR" "$T/usr"
touch "$T/marker"
prefix="$T/usr"

# 1. Install: the archive's single top-level dir is stripped, so bin/ and share/
#    land directly under the prefix (same layout as /usr).
tar -xzf "$archive" --strip-components=1 -C "$prefix"
top=$(tar -tzf "$archive" | sed -n 1p | cut -d/ -f1)  # not head: SIGPIPE under pipefail
tar -tzf "$archive" | grep -v '/$' | sed "s|^$top/||" | sort > "$T/manifest.txt"
installed=$(cd "$prefix" && find . -type f | sed 's|^\./||' | sort)
if [ "$installed" != "$(cat "$T/manifest.txt")" ]; then
  diff "$T/manifest.txt" <(printf '%s\n' "$installed") >&2 || true
  fail "installed file set differs from the archive manifest"
fi
[ -x "$prefix/bin/hermes-app" ] || fail "bin/hermes-app is not executable after install"
echo "--- installed $(wc -l < "$T/manifest.txt") files into $prefix"

# 2. Shared-library resolution: nothing outside /usr, /lib64, /lib.
bad=$(ldd "$prefix/bin/hermes-app" | awk '/=>/ && $3 != "" {print $3}' \
  | grep -v -E '^(/usr/|/lib64/|/lib/)' || true)
[ -z "$bad" ] || fail "non-system libraries resolved: $bad"

# 3. Installed binary, offscreen. Exit code is the verdict.
echo "--- offscreen selftest (installed binary)"
if ! QT_QPA_PLATFORM=offscreen "$prefix/bin/hermes-app" --selftest; then
  fail "selftest exited non-zero"
fi
echo "selftest: exit 0"

# 4. Installed desktop entry validates.
desktop-file-validate "$prefix/share/applications/com.m57.rustyhermes.desktop" \
  || fail "desktop-file-validate failed on the installed .desktop"
echo "desktop-file-validate: ok"

# 5. Uninstall by manifest, then drop directories the removal left empty.
while IFS= read -r f; do
  rm -f -- "$prefix/$f"
done < "$T/manifest.txt"
find "$prefix" -mindepth 1 -depth -type d -empty -delete
residue=$(find "$prefix" -mindepth 1)
if [ -n "$residue" ]; then
  echo "$residue" >&2
  fail "residue left in the prefix after uninstall"
fi
echo "residue in prefix after uninstall: none"

# 6. Nothing written outside the temp root. Only the roots that can be the
#    real home or a shared tmp are checked; $T itself is pruned.
roots=(/tmp /var/tmp)
[ -n "$orig_home" ] && [ "$orig_home" != / ] && [ -d "$orig_home" ] && roots+=("$orig_home")
outside=$(find "${roots[@]}" -xdev -newer "$T/marker" -not -path "$T" -not -path "$T/*" 2>/dev/null || true)
if [ -n "$outside" ]; then
  echo "$outside" >&2
  fail "files written outside the temp root"
fi
echo "writes outside temp root: none"
echo "install-smoke tarball leg ok"
