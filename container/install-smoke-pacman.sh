#!/usr/bin/env bash
# E5.8 leg (b): pacman install smoke. Runs INSIDE the Arch image as the
# unprivileged `builder` user (invoked by `container/run.sh install-smoke-pacman`,
# which `install-smoke` runs after `pkgbuild`).
#
#   input : dist/rusty-hermes-desktop-<ver>-<rel>-x86_64.pkg.tar.zst  (E5.5)
#   steps : sync + install the declared depends -> snapshot /usr and /etc
#           -> pacman -U the package -> pacman -Ql matches the package payload
#           -> offscreen --selftest of /usr/bin/hermes-app
#           -> desktop-file-validate -> pacman -R -> assert no residue in /usr,
#              /etc, and no package file left
#           -> assert nothing was written outside the temp root in HOME or /tmp
#
# The container is the throwaway Arch root: run.sh starts it with --rm, so the
# base image's /usr is only changed for the length of this run. pacman's own
# database (/var/lib/pacman) is pacman's state and is not part of the residue
# check; /usr and /etc are.
set -euo pipefail
cd /work

fail() { echo "install-smoke(pacman): $*" >&2; exit 1; }
pkgname=rusty-hermes-desktop

pkgs=$(ls /work/dist/${pkgname}-*-x86_64.pkg.tar.zst 2>/dev/null || true)
[ "$(printf '%s\n' "$pkgs" | grep -c .)" = 1 ] \
  || fail "expected exactly one package in dist/ (run container/run.sh pkgbuild)"
pkg=$pkgs

orig_home=${HOME:-}
T=$(mktemp -d /tmp/install-smoke-pacman.XXXXXX)
trap 'rm -rf "$T"' EXIT
export HOME="$T/home" XDG_CONFIG_HOME="$T/config" XDG_STATE_HOME="$T/state" TMPDIR="$T/tmp"
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME" "$TMPDIR"
touch "$T/marker"

# 1. Declared depends must be present before pacman -U (it does not resolve
#    them). The list is read from the package's own metadata, not hard-coded.
deps=$(bsdtar -xOf "$pkg" .PKGINFO | awk -F' = ' '$1=="depend" {sub(/[<>=].*/,"",$2); print $2}')
echo "--- declared depends: $(echo $deps)"
sudo pacman -Syu --noconfirm --needed $deps >"$T/deps.log" 2>&1 \
  || { cat "$T/deps.log" >&2; fail "installing depends failed"; }

# 2. Snapshot /usr and /etc before the package goes in. Some /etc subdirs are
#    root-only (sudo is limited to pacman here), so find's permission errors
#    are dropped. Those paths are unreadable both before and after, so the
#    diff below still covers everything readable.
snapshot() { { find /usr /etc -xdev 2>/dev/null || true; } | sort; }
snapshot > "$T/before.txt"

# 3. Install the package.
echo "--- pacman -U $(basename "$pkg")"
sudo pacman -U --noconfirm "$pkg"
pacman -Q "$pkgname" >/dev/null || fail "package not registered after pacman -U"

# 4. Files pacman owns must match the package payload (files only; the
#    payload check is also in pkgbuild-inside.sh, this confirms what landed).
want=$(bsdtar -tf "$pkg" | grep -v '/$' | grep -v '^\.' | sort)
owned=$(pacman -Ql "$pkgname" | awk '$2 !~ /\/$/ {sub(/^[^ ]+ /,""); print}' | sed 's|^/||' | sort)
if [ "$owned" != "$want" ]; then
  diff <(printf '%s\n' "$want") <(printf '%s\n' "$owned") >&2 || true
  fail "pacman -Ql differs from the package payload"
fi
echo "--- installed payload matches the package ($(printf '%s\n' "$owned" | grep -c .) files)"

# 5. Installed binary, offscreen. Exit code is the verdict.
echo "--- offscreen selftest (installed /usr/bin/hermes-app)"
if ! QT_QPA_PLATFORM=offscreen /usr/bin/hermes-app --selftest; then
  fail "selftest exited non-zero"
fi
echo "selftest: exit 0"

# 6. Installed desktop entry validates.
desktop-file-validate /usr/share/applications/com.m57.rustyhermes.desktop \
  || fail "desktop-file-validate failed on the installed .desktop"
echo "desktop-file-validate: ok"

# 7. Uninstall.
echo "--- pacman -R $pkgname"
sudo pacman -R --noconfirm "$pkgname"
if pacman -Q "$pkgname" >/dev/null 2>&1; then
  fail "package still registered after pacman -R"
fi
for f in $want; do
  if [ -e "/$f" ]; then fail "package file still present after pacman -R: /$f"; fi
done

# 8. Residue: /usr and /etc must match the pre-install snapshot exactly.
snapshot > "$T/after.txt"
if ! diff "$T/before.txt" "$T/after.txt" > "$T/residue.txt"; then
  cat "$T/residue.txt" >&2
  fail "residue in /usr or /etc after pacman -R (see diff above)"
fi
echo "residue in /usr and /etc after pacman -R: none"

# 9. Nothing written outside the temp root in the real home or /tmp. Only
#    regular files count: pacman's own scratch churn changes the mtime of
#    /tmp itself, and that is not a write by the app.
roots=(/tmp /var/tmp)
[ -n "$orig_home" ] && [ "$orig_home" != / ] && [ -d "$orig_home" ] && roots+=("$orig_home")
outside=$(find "${roots[@]}" -xdev -type f -newer "$T/marker" -not -path "$T" -not -path "$T/*" 2>/dev/null || true)
if [ -n "$outside" ]; then
  echo "$outside" >&2
  fail "files written outside the temp root"
fi
echo "writes outside temp root: none"
echo "install-smoke pacman leg ok"
