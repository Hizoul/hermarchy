#!/usr/bin/env bash
# E5.5 Arch package build, runs INSIDE the Arch image (invoked by
# `container/run.sh pkgbuild`) as the unprivileged `builder` user, in
# /work/packaging/arch.
#
#   input : the working tree at /work (tracked + untracked, not ignored)
#   output: dist/hermarchy-desktop-<ver>-<rel>-x86_64.pkg.tar.zst
#           dist/namcap-PKGBUILD.txt, dist/namcap-package.txt
#           (dist/ is gitignored; nothing is written to the repo except
#           .SRCINFO, which is only checked here, never regenerated)
#
# The package compiles hermarchy (crate hermes-app) from this source inside the Arch image,
# against Arch's qt6-base. No binary from another build is used.
#
# makepkg work dirs and the cargo home live in the private volume at /build,
# never in the repo.
set -euo pipefail
cd /work/packaging/arch

export BUILDDIR=/build/makepkg
export SRCDEST=/build/srcdest
export PKGDEST=/work/dist
export CARGO_HOME=/build/cargo
mkdir -p "$BUILDDIR" "$SRCDEST" "$PKGDEST" "$CARGO_HOME"

# makepkg resolves a local source by name in the PKGBUILD directory, so the
# source archive is written next to the PKGBUILD for the build only. Its top
# directory is hermarchy-desktop-<pkgver>/, the layout the PKGBUILD expects.
pkgver=$(awk -F= '/^pkgver=/ {print $2; exit}' PKGBUILD)
top="hermarchy-desktop-${pkgver}"
src_name="${top}-src.tar.gz"
src_copy="$PWD/$src_name"
trap 'rm -f "$src_copy"' EXIT
(
  cd /work
  git ls-files -z --cached --others --exclude-standard \
    | tar --null -T - --transform "s,^,$top/," \
        --owner=0 --group=0 --numeric-owner \
        --mtime="@$(date +%s)" \
        -czf "$src_copy"
)
echo "--- source archive: $src_name ($(tar -tzf "$src_copy" | wc -l) entries)"

# 1. Build. -s installs makedepends/depends via sudo pacman (see Containerfile.arch).
# The image is cached, so its pacman sync DB is whatever it was at image build
# time; mirrors drop superseded versions (404 on e.g. qt6-base-6.12.0-3). Refresh
# the DB and upgrade the image's base packages right before installing deps.
sudo pacman -Syu --noconfirm
# Old packages are removed first so the single-package check below is exact.
rm -f /work/dist/hermarchy-desktop-*.pkg.tar.zst
# No --cleanbuild: it would also wipe the cargo target, which lives outside
# srcdir (/build/makepkg-target) and must survive between runs. Instead clear
# only the extracted sources: makepkg keeps $srcdir, so a file deleted from the
# tree would otherwise survive in it and still compile.
pkgname=$(awk -F= '/^pkgname=/ {print $2; exit}' PKGBUILD)
rm -rf "$BUILDDIR/$pkgname/src"
makepkg -sf --noconfirm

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
  usr/bin/hermarchy \
  usr/share/applications/click.mmb2.hermarchy.desktop \
  usr/share/icons/hicolor/scalable/apps/click.mmb2.hermarchy.svg \
  usr/share/doc/hermarchy-desktop/README.md \
  usr/share/licenses/hermarchy-desktop/LICENSE | sort)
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
