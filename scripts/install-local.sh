#!/usr/bin/env bash
# Build the hermarchy-desktop Arch package on this host (no container) and install it.
# Meant for after pulling changes that were already tested in the container.
# Usage: scripts/install-local.sh
#
# The container recipe (packaging/arch/PKGBUILD) is reused; only its
# container-specific /build target dir is rewritten to a host path so rebuilds
# stay incremental.
set -euo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$repo_root/target/makepkg}"
export QMAKE="${QMAKE:-/usr/bin/qmake6}"

pkgname=$(awk -F= '/^pkgname=/ {print $2; exit}' packaging/arch/PKGBUILD)
pkgver=$(awk -F= '/^pkgver=/ {print $2; exit}' packaging/arch/PKGBUILD)
top="$pkgname-$pkgver"

work="$(mktemp -d "${TMPDIR:-/tmp}/hermarchy-local.XXXXXX")"
trap 'rm -rf "$work"' EXIT

# Source = working tree (tracked + untracked, not ignored), as in container/pkgbuild-inside.sh.
git ls-files -z --cached --others --exclude-standard \
    | tar --null -T - --transform "s,^,$top/," --owner=0 --group=0 --numeric-owner \
          -czf "$work/$top-src.tar.gz"

sed "s,/build/makepkg-target,$CARGO_TARGET_DIR," packaging/arch/PKGBUILD > "$work/PKGBUILD"
bash -n "$work/PKGBUILD"
desktop-file-validate packaging/click.mmb2.hermarchy.desktop

cd "$work"
makepkg -si --noconfirm
