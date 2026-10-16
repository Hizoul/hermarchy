#!/usr/bin/env bash
# E5.5 Arch package build, runs INSIDE the Arch image (invoked by
# `container/run.sh pkgbuild`) as the unprivileged `builder` user, in
# /work/packaging/arch.
#
#   input : dist/rusty-hermes-desktop-<ver>-linux-x86_64.tar.gz  (E5.3)
#   output: dist/rusty-hermes-desktop-<ver>-<rel>-x86_64.pkg.tar.zst
#           dist/namcap-PKGBUILD.txt, dist/namcap-package.txt
#           (dist/ is gitignored; nothing is written to the repo except
#           .SRCINFO, which is only checked here, never regenerated)
#
# makepkg work dirs live in the private volume at /build, never in the repo.
set -euo pipefail
cd /work/packaging/arch

export BUILDDIR=/build/makepkg
export SRCDEST=/build/srcdest
export PKGDEST=/work/dist
mkdir -p "$BUILDDIR" "$SRCDEST" "$PKGDEST"

# makepkg resolves a local source by name in the PKGBUILD directory, so the
# E5.3 archive is copied next to the PKGBUILD for the build only.
tarball=$(ls /work/dist/rusty-hermes-desktop-*-linux-x86_64.tar.gz)
src_copy="$PWD/$(basename "$tarball")"
cp -f "$tarball" "$src_copy"
trap 'rm -f "$src_copy"' EXIT

# 1. Build. -s installs makedepends/depends via sudo pacman (see Containerfile.arch).
# Old packages are removed first so the single-package check below is exact.
rm -f /work/dist/rusty-hermes-desktop-*.pkg.tar.zst
makepkg -sf --noconfirm --cleanbuild

pkgfile=$(makepkg --packagelist)
if [ "$(printf '%s\n' "$pkgfile" | wc -l)" != 1 ]; then
  echo "pkgbuild: makepkg produced more than one package:" >&2
  printf '%s\n' "$pkgfile" >&2
  exit 1
fi
echo "--- package: $pkgfile"
if [ ! -f "$pkgfile" ]; then
  echo "pkgbuild: expected package $pkgfile not found" >&2
  exit 1
fi

# 2. File list. Metadata entries (.PKGINFO, .BUILDINFO, .MTREE, .INSTALL) are
#    not payload and are excluded; directories are excluded too.
actual=$(bsdtar -tf "$pkgfile" | grep -v '/$' | grep -v '^\.' | sort)
want=$(printf '%s\n' \
  usr/bin/hermes-app \
  usr/share/applications/com.m57.rustyhermes.desktop \
  usr/share/icons/hicolor/scalable/apps/com.m57.rustyhermes.svg \
  usr/share/doc/rusty-hermes-desktop/README.md \
  usr/share/licenses/rusty-hermes-desktop/LICENSE | sort)
echo "--- payload files:"
printf '%s\n' "$actual"
if [ "$actual" != "$want" ]; then
  echo "pkgbuild: package file set differs from the E5.3 layout" >&2
  diff <(printf '%s\n' "$want") <(printf '%s\n' "$actual") >&2 || true
  exit 1
fi
echo "--- pacman -Qip:"
pacman -Qip "$pkgfile"

# 3. namcap: record the full output; gate on errors (E: lines).
namcap PKGBUILD > /work/dist/namcap-PKGBUILD.txt 2>&1 || true
namcap "$pkgfile" > /work/dist/namcap-package.txt 2>&1 || true
echo "--- namcap PKGBUILD:"; cat /work/dist/namcap-PKGBUILD.txt
echo "--- namcap package:";  cat /work/dist/namcap-package.txt
if grep -h '^E:' /work/dist/namcap-PKGBUILD.txt /work/dist/namcap-package.txt >&2; then
  echo "pkgbuild: namcap reported errors (E:)" >&2
  exit 1
fi

# 4. .SRCINFO must match what the PKGBUILD generates now.
makepkg --printsrcinfo > /build/SRCINFO.generated
if ! diff -u .SRCINFO /build/SRCINFO.generated; then
  echo "pkgbuild: .SRCINFO is out of sync (regenerate with: makepkg --printsrcinfo > .SRCINFO)" >&2
  exit 1
fi
echo ".SRCINFO in sync"
echo "pkgbuild ok: $pkgfile"
