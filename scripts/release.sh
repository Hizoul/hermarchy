#!/usr/bin/env bash
# E5.7 release chain: one entry point from the current commit to the
# packaging artifacts. It stops before any publication.
#
#   scripts/release.sh <version> [--write] [--allow-dirty]
#   scripts/release.sh --self-check
#   container/run.sh release-dry-run     (self-check, then <Cargo version>)
#
# Chain. Every build step runs in podman through container/run.sh:
#   1. release   container/run.sh tarball: E5.2 release build, then the E5.3
#                tarball (dist/rusty-hermes-desktop-<ver>-linux-x86_64.tar.gz)
#   2. checksums dist/SHA256SUMS is checked with sha256sum -c
#   3. PKGBUILD  planned copy in dist/release/PKGBUILD: pkgver and sha256sums
#                updated from the tarball checksum (pkgrel resets to 1 when
#                the version changes)
#   4. .SRCINFO  makepkg --printsrcinfo in the Arch image on the planned
#                PKGBUILD, written to dist/release/.SRCINFO
#   5. diff      the planned changes are printed. Only with --write are the
#                two planned files copied over packaging/arch/. Nothing is
#                committed.
#
# Dry-run is the default. The script never creates git tags, commits, pushes,
# uploads, or writes to any remote. It refuses a dirty tree unless
# --allow-dirty is given, because the sha256 must match a commit. The version
# argument must equal the Cargo.toml version.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
name=rusty-hermes-desktop
arch=x86_64

die() {
  echo "release: $*" >&2
  exit 1
}

usage() {
  cat <<'EOF'
usage: scripts/release.sh <version> [--write] [--allow-dirty]
       scripts/release.sh --self-check

  <version>      must equal the Cargo.toml version
  --write        copy the planned PKGBUILD and .SRCINFO into packaging/arch/
  --allow-dirty  build from a dirty tree (the sha256 will not match a commit)
  --self-check   prove the mismatch and dirty-tree refusals (no build)
EOF
}

cargo_version() {
  awk -F'"' '/^version *=/ {print $2; exit}' "$1/Cargo.toml"
}

check_clean() {
  local repo=$1 allow_dirty=$2 dirty
  dirty=$(git -C "$repo" status --porcelain)
  if [ -n "$dirty" ]; then
    if [ "$allow_dirty" != 1 ]; then
      printf '%s\n' "$dirty" >&2
      die "dirty tree refused: commit or stash first (the sha256 must match a commit), or pass --allow-dirty"
    fi
    echo "release: WARNING: building from a dirty tree (--allow-dirty)" >&2
  fi
}

self_check() {
  local cargo out
  cargo=$(cargo_version "$root")
  selfcheck_tmp=$(mktemp -d "${TMPDIR:-/tmp}/release-selfcheck.XXXXXX")
  trap 'rm -rf "$selfcheck_tmp"' EXIT

  # 1. A version that does not match Cargo.toml must fail before any build.
  if out=$("$root/scripts/release.sh" 9.9.9 2>&1); then
    die "self-check: mismatched version 9.9.9 was accepted"
  fi
  grep -q 'version mismatch' <<<"$out" \
    || die "self-check: mismatch refused, but not for the version check: $out"
  echo "self-check: mismatched version refused"

  # 2. A dirty tree must be refused. A throwaway clone of HEAD is used so the
  #    real working tree is never touched.
  git clone --quiet --no-hardlinks "$root" "$selfcheck_tmp/clone"
  cp -f "$root/scripts/release.sh" "$selfcheck_tmp/clone/scripts/release.sh"
  : > "$selfcheck_tmp/clone/SELF_CHECK_DIRTY"
  if out=$("$selfcheck_tmp/clone/scripts/release.sh" "$cargo" 2>&1); then
    die "self-check: dirty tree was accepted"
  fi
  grep -q 'dirty tree refused' <<<"$out" \
    || die "self-check: dirty tree not refused as expected: $out"
  echo "self-check: dirty tree refused"
  echo "self-check ok"
}

version=""
write=0
allow_dirty=0
while [ $# -gt 0 ]; do
  case "$1" in
    --write) write=1 ;;
    --allow-dirty) allow_dirty=1 ;;
    --self-check) self_check; exit 0 ;;
    -h|--help) usage; exit 0 ;;
    -*) usage >&2; die "unknown option: $1" ;;
    *)
      [ -z "$version" ] || die "only one version argument is allowed"
      version=$1
      ;;
  esac
  shift
done
[ -n "$version" ] || { usage >&2; exit 2; }

# Version gate: the argument must match Cargo.toml.
cargo=$(cargo_version "$root")
[ -n "$cargo" ] || die "cannot read version from Cargo.toml"
[ "$version" = "$cargo" ] \
  || die "version mismatch: argument '$version' != Cargo.toml '$cargo'"

check_clean "$root" "$allow_dirty"
commit=$(git -C "$root" rev-parse --short HEAD)

# 1. release build + tarball (both run in podman).
"$root/container/run.sh" tarball

tarball="$root/dist/$name-$version-linux-$arch.tar.gz"
sums="$root/dist/SHA256SUMS"
[ -f "$tarball" ] || die "missing $tarball after the tarball step"

# 2. checksums.
(cd "$root/dist" && sha256sum -c SHA256SUMS)
sha=$(awk '{print $1; exit}' "$sums")
listed=$(awk '{print $2; exit}' "$sums")
[ "$listed" = "$(basename "$tarball")" ] \
  || die "SHA256SUMS lists '$listed', expected $(basename "$tarball")"

# 3. planned PKGBUILD. Nothing under packaging/ is touched yet.
plan="$root/dist/release"
rm -rf "$plan"
mkdir -p "$plan"
cur_pkgver=$(awk -F= '/^pkgver=/ {print $2; exit}' "$root/packaging/arch/PKGBUILD")
cur_pkgrel=$(awk -F= '/^pkgrel=/ {print $2; exit}' "$root/packaging/arch/PKGBUILD")
if [ "$cur_pkgver" = "$version" ]; then rel=$cur_pkgrel; else rel=1; fi
sed -e "s/^pkgver=.*/pkgver=$version/" \
    -e "s/^pkgrel=.*/pkgrel=$rel/" \
    -e "s/^sha256sums=('[0-9a-f]*')\$/sha256sums=('$sha')/" \
    "$root/packaging/arch/PKGBUILD" > "$plan/PKGBUILD"
grep -qx "pkgver=$version" "$plan/PKGBUILD" || die "planned PKGBUILD: pkgver not set"
grep -qx "sha256sums=('$sha')" "$plan/PKGBUILD" || die "planned PKGBUILD: sha256sums not set"

# 4. .SRCINFO from the planned PKGBUILD, generated by makepkg in the Arch image.
image=localhost/rusty-hermes-arch:latest
podman image exists "$image" || "$root/container/build-arch.sh"
podman run --rm --userns=keep-id \
  -v "$root":/work:z \
  -w /work/dist/release \
  "$image" makepkg --printsrcinfo > "$plan/.SRCINFO" \
  || die "makepkg --printsrcinfo failed on the planned PKGBUILD"
[ -s "$plan/.SRCINFO" ] || die "planned .SRCINFO is empty"

# 5. diff, and write only when asked.
echo "--- PKGBUILD: packaging/arch/PKGBUILD -> dist/release/PKGBUILD"
diff -u "$root/packaging/arch/PKGBUILD" "$plan/PKGBUILD" || true
echo "--- .SRCINFO: packaging/arch/.SRCINFO -> dist/release/.SRCINFO"
diff -u "$root/packaging/arch/.SRCINFO" "$plan/.SRCINFO" || true

if [ "$write" = 1 ]; then
  cp -f "$plan/PKGBUILD" "$root/packaging/arch/PKGBUILD"
  cp -f "$plan/.SRCINFO" "$root/packaging/arch/.SRCINFO"
  mode="write (packaging/arch/ updated, not committed)"
else
  mode="dry-run (packaging/arch/ unchanged; re-run with --write to apply)"
fi

echo "--- release chain ok"
echo "  version:          $version (HEAD $commit)"
echo "  tarball:          $tarball"
echo "  SHA256SUMS:       $sums (sha256 $sha)"
echo "  planned PKGBUILD: $plan/PKGBUILD"
echo "  planned .SRCINFO: $plan/.SRCINFO"
echo "  mode:             $mode"
echo "  no git tag, commit, push, or upload was made"
