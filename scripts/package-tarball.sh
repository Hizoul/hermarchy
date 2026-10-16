#!/usr/bin/env bash
# E5.3 relocatable release tarball + SHA256SUMS. Runs INSIDE the dev image
# (invoked by `container/run.sh tarball`, which runs `container/run.sh release`
# first).
#
#   input : target/release-dist/hermes-app          (E5.2 release binary)
#   output: dist/rusty-hermes-desktop-<ver>-linux-x86_64.tar.gz
#           dist/SHA256SUMS
#
# The binary is copied into a staging tree and stripped there, so the E5.2
# release binary is never modified. The archive is reproducible: fixed mtime
# (SOURCE_DATE_EPOCH = last commit touching the shipped inputs), sorted entries, root:root numeric
# owners, gzip without name/timestamp. The file set is asserted exactly.
set -euo pipefail
cd /work

name=rusty-hermes-desktop
arch=x86_64
version=$(awk -F'"' '/^version *=/ {print $2; exit}' Cargo.toml)
if [ -z "$version" ]; then
  echo "tarball: cannot read version from Cargo.toml" >&2
  exit 1
fi
top="$name-$version"
archive_name="$name-$version-linux-$arch.tar.gz"

bin_src=target/release-dist/hermes-app
if [ ! -x "$bin_src" ]; then
  echo "tarball: missing $bin_src (run container/run.sh release first)" >&2
  exit 1
fi

# Timestamp = last commit that touches a shipped input, not HEAD. A HEAD-based
# epoch changes the archive (and the PKGBUILD sha256sums that pin it) on every
# commit, including packaging-only commits. Paths: everything that feeds the
# binary, the desktop entry, the icon, README and LICENSE, plus this script.
# packaging/arch/ is deliberately not listed: the Arch package builds from
# source and does not use this archive (E5.5 rework).
export SOURCE_DATE_EPOCH
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct HEAD -- \
  Cargo.toml Cargo.lock crates README.md LICENSE scripts/package-tarball.sh \
  packaging/com.m57.rustyhermes.desktop packaging/icons)
if [ -z "$SOURCE_DATE_EPOCH" ]; then
  echo "tarball: cannot derive SOURCE_DATE_EPOCH from git history" >&2
  exit 1
fi

out=dist
stage=$out/.stage
rm -rf "$stage" "$out/$archive_name" "$out/SHA256SUMS"
mkdir -p "$stage"

# Layout (AGENTS/E5.3 decision): nothing outside this list ships.
expected=(
  "$top/bin/hermes-app"
  "$top/share/applications/com.m57.rustyhermes.desktop"
  "$top/share/icons/hicolor/scalable/apps/com.m57.rustyhermes.svg"
  "$top/share/doc/$name/README.md"
  "$top/share/doc/$name/LICENSE"
)

root="$stage/$top"
install -D -m 0755 "$bin_src" "$root/bin/hermes-app"
size_before=$(stat -c %s "$bin_src")
strip --strip-unneeded "$root/bin/hermes-app"
size_after=$(stat -c %s "$root/bin/hermes-app")

install -D -m 0644 packaging/com.m57.rustyhermes.desktop \
  "$root/share/applications/com.m57.rustyhermes.desktop"
install -D -m 0644 packaging/icons/hicolor/scalable/apps/com.m57.rustyhermes.svg \
  "$root/share/icons/hicolor/scalable/apps/com.m57.rustyhermes.svg"
install -D -m 0644 README.md "$root/share/doc/$name/README.md"
install -D -m 0644 LICENSE "$root/share/doc/$name/LICENSE"

# The staged tree must hold exactly the expected files.
staged=$(cd "$stage" && find . -type f | sed 's|^\./||' | sort)
want=$(printf '%s\n' "${expected[@]}" | sort)
if [ "$staged" != "$want" ]; then
  echo "tarball: staged tree differs from the expected file set" >&2
  diff <(printf '%s\n' "$want") <(printf '%s\n' "$staged") >&2 || true
  exit 1
fi

archive="$out/$archive_name"
(cd "$stage" && tar --sort=name --mtime="@$SOURCE_DATE_EPOCH" \
  --owner=0 --group=0 --numeric-owner --format=gnu \
  -cf - "${expected[@]}") | gzip -n -9 > "$archive"

# Assert the archive itself: exact file set, regular files only, root owner.
listing=$(tar -tvzf "$archive")
if printf '%s\n' "$listing" | grep -v '^-' | grep -q .; then
  echo "tarball: archive contains non-regular entries" >&2
  exit 1
fi
if printf '%s\n' "$listing" | awk '$2 != "0/0" {bad=1} END {exit !bad}'; then
  echo "tarball: archive contains entries not owned by 0/0" >&2
  exit 1
fi
actual=$(tar -tzf "$archive" | sort)
if [ "$actual" != "$want" ]; then
  echo "tarball: archive file set differs from the expected list" >&2
  diff <(printf '%s\n' "$want") <(printf '%s\n' "$actual") >&2 || true
  exit 1
fi

(cd "$out" && sha256sum "$archive_name" > SHA256SUMS && sha256sum -c SHA256SUMS)
rm -rf "$stage"

echo "--- archive: $out/$archive_name"
echo "--- files:"
printf '%s\n' "$actual"
echo "--- binary size: before strip ${size_before} bytes, after ${size_after} bytes"
echo "--- sha256 (SHA256SUMS):"
cat "$out/SHA256SUMS"
echo "tarball ok"
