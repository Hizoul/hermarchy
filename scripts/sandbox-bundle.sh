#!/usr/bin/env bash
# Build a self-contained runtime bundle of the release binary so it can run on
# a host WITHOUT Qt (e.g. the agent sandbox with its X display for
# computer_use). Runs INSIDE the dev image:
#
#   container/run.sh release                       # builds target/release-dist/hermes-app
#   container/run.sh bash scripts/sandbox-bundle.sh
#   target/sandbox-bundle/run.sh                   # on the host/sandbox, DISPLAY must be set
#
# The bundle carries the binary, every shared library it and the Qt plugins
# need (including glibc and the dynamic loader, so the host glibc version does
# not matter), the Qt plugins and the QML modules.
set -euo pipefail
cd /work
bin=target/release-dist/hermes-app
[ -x "$bin" ] || { echo "missing $bin (run container/run.sh release first)" >&2; exit 1; }
out=target/sandbox-bundle
rm -rf "$out"
mkdir -p "$out/lib" "$out/plugins"
cp "$bin" "$out/hermes-app"
plugins=/usr/lib64/qt6/plugins
for d in platforms xcbglintegrations imageformats iconengines platformthemes platforminputcontexts egldeviceintegrations tls; do
  [ -d "$plugins/$d" ] && cp -r "$plugins/$d" "$out/plugins/"
done
cp -r /usr/lib64/qt6/qml "$out/qml"
# Every ELF in the bundle -> its resolved libs, transitively via ldd.
find "$out" -type f \( -name '*.so*' -o -name hermes-app \) -print0 \
  | xargs -0 -n1 ldd 2>/dev/null \
  | awk '/=> \// {print $3} /^\s*\/lib64\/ld-linux/ {print $1}' \
  | sort -u | while read -r lib; do cp -L "$lib" "$out/lib/"; done
cp -L /lib64/ld-linux-x86-64.so.2 "$out/lib/"
cat > "$out/run.sh" <<'RUN'
#!/usr/bin/env bash
# Start the bundled hermes-app on the current DISPLAY (xcb). Extra args pass through.
here="$(cd "$(dirname "$0")" && pwd)"
export QT_PLUGIN_PATH="$here/plugins" QML_IMPORT_PATH="$here/qml" QML2_IMPORT_PATH="$here/qml"
export QT_QPA_PLATFORM="${QT_QPA_PLATFORM:-xcb}"
exec "$here/lib/ld-linux-x86-64.so.2" --library-path "$here/lib" "$here/hermes-app" "$@"
RUN
chmod +x "$out/run.sh"
du -sh "$out"
