#!/usr/bin/env bash
# Run a command inside the dev image with the repo mounted at /work.
#
# Shorthand dispatch (run cargo in the container):
#   container/run.sh test     -> cargo test --workspace
#   container/run.sh build    -> cargo build --workspace
#   container/run.sh clippy   -> cargo clippy --workspace --all-targets -- -D warnings
#   container/run.sh fmt      -> cargo fmt --all -- --check
#   container/run.sh selftest -> build hermes-app + run the offscreen smoke
#                                (T6 shell replay + T8 chatsmoke + E1.2
#                                sessionsmoke + E1.4 logssmoke + E2.2
#                                cronsmoke + E2.4 kanbansmoke; offscreen
#                                platform forced itself; exit code is the
#                                verdict)
#   container/run.sh analyticssmoke -> E4.3 analytics screen offscreen smoke
#                                (scripts/smoke-analytics.sh wraps it)
#   container/run.sh packaging-check -> E5.4 freedesktop assets: validates
#                                packaging/*.desktop (desktop-file-validate)
#                                and the hicolor SVG (xmllint --noout)
#   container/run.sh smoke    -> card gate scoped to hermes-app: fmt + clippy
#                                + unit tests + color-literal guard + selftest
#                                + chatsmoke + sessionsmoke + logssmoke
#                                + cronsmoke + kanbansmoke + settingssmoke
#   container/run.sh release  -> E5.2 release build of the app binary
#                                (cargo build --release -p hermes-app, same
#                                image). Prints the binary path + sha256 and
#                                copies it to target/release-dist/hermes-app
#                                in the repo (gitignored). Then checks ldd
#                                (no resolved lib outside /usr or /lib64) and
#                                runs the release binary with
#                                QT_QPA_PLATFORM=offscreen --selftest. Uses
#                                its own cache volume (HERMES_RELEASE_CACHE,
#                                default hermes-desktop-release-cache) so it
#                                never contends with the dev cache.
#   container/run.sh tarball  -> E5.3 relocatable release tarball. Runs
#                                `release` first, then scripts/package-tarball.sh
#                                inside the image: writes
#                                dist/rusty-hermes-desktop-<ver>-linux-x86_64.tar.gz
#                                and dist/SHA256SUMS (both gitignored). The
#                                archive is reproducible and its file set is
#                                asserted by the script.
#   container/run.sh pkgbuild -> E5.5 Arch package. Runs `tarball` first, then
#                                makepkg -s inside the Arch image
#                                (Containerfile.arch, built on demand by
#                                build-arch.sh) as an unprivileged builder.
#                                Writes dist/rusty-hermes-desktop-<ver>-<rel>-
#                                x86_64.pkg.tar.zst and namcap logs to dist/.
#                                Asserts the payload file list and .SRCINFO sync.
#                                Private build volume: rusty-hermes-arch-build.
#   container/run.sh hostnet CMD... -> same image/paths with --network host,
#                                for the LIVE-dashboard legs (live-gw, live-e2e):
#                                the podman bridge cannot reach a host-bound
#                                loopback dashboard (127.0.0.1 in the container
#                                is the container's own loopback), host-network
#                                mode shares the host's netns instead. CMD runs
#                                verbatim (typically: env LIVE_GW_URL=… cargo test …).
# Anything else runs verbatim inside the image, e.g.
#   container/run.sh cargo test -p hermes-proto
#   container/run.sh bash
#
# Every invocation is a fresh container; cargo registry + target dir live in
# the hermes-desktop-cache volume so builds stay warm across invocations.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
net=()
cache_vol=hermes-desktop-cache
cache_mount=/cache
image=localhost/hermes-desktop-dev:latest
workdir=/work
case "${1:-bash}" in
  hostnet) net+=("--network" "host"); shift ;;
  release)
    cache_vol="${HERMES_RELEASE_CACHE:-hermes-desktop-release-cache}"
    set -- bash container/release-inside.sh ;;
  tarball)
    cache_vol="${HERMES_RELEASE_CACHE:-hermes-desktop-release-cache}"
    "$root/container/run.sh" release
    set -- bash scripts/package-tarball.sh ;;
  pkgbuild)
    # E5.5: makepkg in the Arch image on top of the E5.3 tarball. Runs the
    # tarball step first so dist/ holds the archive the PKGBUILD pins.
    "$root/container/run.sh" tarball
    image=localhost/rusty-hermes-arch:latest
    cache_vol=rusty-hermes-arch-build
    cache_mount=/build
    workdir=/work/packaging/arch
    podman image exists "$image" || "$root/container/build-arch.sh"
    set -- bash /work/container/pkgbuild-inside.sh ;;
  test)    set -- cargo test --workspace ;;
  build)   set -- cargo build --workspace ;;
  clippy)  set -- cargo clippy --workspace --all-targets -- -D warnings ;;
  fmt)     set -- cargo fmt --all -- --check ;;
  selftest) set -- cargo run -q -p hermes-app -- --selftest ;;
  chatsmoke) set -- cargo run -q -p hermes-app -- --chatsmoke ;;
  sessionsmoke) set -- cargo run -q -p hermes-app -- --sessionsmoke ;;
  logssmoke) set -- cargo run -q -p hermes-app -- --logssmoke ;;
  cronsmoke) set -- cargo run -q -p hermes-app -- --cronsmoke ;;
  kanbansmoke) set -- cargo run -q -p hermes-app -- --kanbansmoke ;;
  settingssmoke) set -- cargo run -q -p hermes-app -- --settingssmoke ;;
  analyticssmoke) set -- cargo run -q -p hermes-app -- --analyticssmoke ;;
  packaging-check) set -- bash -c "
       desktop-file-validate packaging/com.m57.rustyhermes.desktop &&
       xmllint --noout packaging/icons/hicolor/scalable/apps/com.m57.rustyhermes.svg &&
       echo 'packaging-check ok'" ;;
  smoke)  set -- bash -c "cargo fmt -p hermes-app -- --check &&
       cargo clippy -p hermes-app --all-targets -- -D warnings &&
       cargo test -p hermes-app &&
       scripts/check-color-literals.sh &&
       cargo run -q -p hermes-app -- --selftest &&
       cargo run -q -p hermes-app -- --chatsmoke &&
       cargo run -q -p hermes-app -- --sessionsmoke &&
       cargo run -q -p hermes-app -- --logssmoke &&
       cargo run -q -p hermes-app -- --cronsmoke &&
       cargo run -q -p hermes-app -- --kanbansmoke &&
       cargo run -q -p hermes-app -- --settingssmoke &&
       cargo run -q -p hermes-app -- --analyticssmoke" ;;
  bash|sh) : ;;
esac
exec podman run --rm -i \
  ${net[@]+"${net[@]}"} \
  --userns=keep-id \
  -v "$root":/work:z \
  -v "$cache_vol":"$cache_mount" \
  -w "$workdir" \
  "$image" "$@"