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
#                                copies it to target/release-dist/hermarchy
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
#                                dist/hermarchy-desktop-<ver>-linux-x86_64.tar.gz
#                                and dist/SHA256SUMS (both gitignored). The
#                                archive is reproducible and its file set is
#                                asserted by the script.
#   container/run.sh release-dry-run -> E5.7 release chain, dry-run only:
#                                scripts/release.sh --self-check, then
#                                scripts/release.sh <Cargo version>. Chains
#                                release, tarball, SHA256SUMS, the planned
#                                PKGBUILD/.SRCINFO in dist/release/ and prints
#                                the diff. Never tags, commits, pushes, or
#                                uploads; packaging/arch/ is left unchanged.
#   container/run.sh pkgbuild -> E5.5 Arch package. Runs `tarball` first, then
#                                makepkg -s inside the Arch image
#                                (Containerfile.arch, built on demand by
#                                build-arch.sh) as an unprivileged builder.
#                                Writes dist/hermarchy-desktop-<ver>-<rel>-
#                                x86_64.pkg.tar.zst and namcap logs to dist/.
#                                Asserts the payload file list and .SRCINFO sync.
#                                Private build volume: hermarchy-arch-build.
#   container/run.sh install-smoke -> E5.8 install/run/uninstall smoke. Runs
#                                `pkgbuild`, then two legs, each in its own
#                                throwaway container with HOME/XDG/TMPDIR in a
#                                temp root: (a) install-smoke-tarball extracts
#                                the E5.3 archive into a temp prefix, runs the
#                                installed binary offscreen, validates the
#                                .desktop, uninstalls by manifest; (b)
#                                install-smoke-pacman pacman -U's the E5.5
#                                package in the Arch image, runs it, pacman -R,
#                                and diffs /usr + /etc against a pre-install
#                                snapshot. Both assert no residue and no writes
#                                outside the temp root. The Omarchy adapter leg
#                                is n/a (E5.6 no-op: no adapter code exists).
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
#
# Output: gate-style runs (everything except bash/sh and hostnet's shell) print
# a banner `== [n/N] <command>` before each step and tee the output to the
# terminal and a log: $HERMES_GATE_LOG, else /tmp/rh-run-<command>.log
# (overwritten per run). The log always ends with `EXIT=<code>`. Each smoke
# step is its own container, so a `tail -f` of the log follows the run live.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
net=()
cache_vol=hermes-desktop-cache
cache_mount=/cache
image=localhost/hermes-desktop-dev:latest
workdir=/work
steps=()
# Optional cargo knobs from the caller (CI sets these to keep the shared
# target dir small: no incremental state, no debug info).
cargo_env=()
for var in CARGO_INCREMENTAL CARGO_PROFILE_DEV_DEBUG CARGO_PROFILE_TEST_DEBUG; do
  if [ -n "${!var:-}" ]; then
    cargo_env+=(-e "$var=${!var}")
  fi
done
dispatch="${1:-bash}"
case "${1:-bash}" in
  hostnet) net+=("--network" "host"); shift ;;
  release)
    cache_vol="${HERMES_RELEASE_CACHE:-hermes-desktop-release-cache}"
    set -- bash container/release-inside.sh ;;
  tarball)
    cache_vol="${HERMES_RELEASE_CACHE:-hermes-desktop-release-cache}"
    "$root/container/run.sh" release
    set -- bash scripts/package-tarball.sh ;;
  release-dry-run)
    # E5.7: the self-check (mismatch + dirty-tree refusals), then the full
    # chain at the Cargo.toml version. Dry-run: no tag, push, or upload, and
    # packaging/arch/ stays unchanged. Runs on the host and calls podman itself.
    "$root/scripts/release.sh" --self-check
    exec "$root/scripts/release.sh" \
      "$(awk -F'"' '/^version *=/ {print $2; exit}' "$root/Cargo.toml")" ;;
  pkgbuild)
    # E5.5: makepkg in the Arch image. The package compiles hermes-app from
    # the working-tree source against Arch's qt6-base; the E5.3 tarball is not
    # an input (no Fedora-built binary is repackaged).
    image=localhost/hermarchy-arch:latest
    cache_vol=hermarchy-arch-build
    cache_mount=/build
    workdir=/work/packaging/arch
    podman image exists "$image" || "$root/container/build-arch.sh"
    set -- bash /work/container/pkgbuild-inside.sh ;;
  install-smoke)
    # E5.8: install/run/uninstall smoke for the packaged app. Runs `tarball`
    # (leg a input) and `pkgbuild` (leg b input), then both legs. Each leg is
    # its own container, so a failure in one is reported as that leg's
    # failure. A leg that does not run is a failure too, never a silent skip.
    "$root/container/run.sh" tarball
    "$root/container/run.sh" pkgbuild
    "$root/container/run.sh" install-smoke-tarball
    "$root/container/run.sh" install-smoke-pacman
    echo "install-smoke ok: tarball leg + pacman leg"
    exit 0 ;;
  install-smoke-tarball)
    set -- bash container/install-smoke-tarball.sh ;;
  install-smoke-pacman)
    image=localhost/hermarchy-arch:latest
    cache_vol=hermarchy-arch-build
    cache_mount=/build
    podman image exists "$image" || "$root/container/build-arch.sh"
    set -- bash /work/container/install-smoke-pacman.sh ;;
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
       desktop-file-validate packaging/click.mmb2.hermarchy.desktop &&
       xmllint --noout packaging/icons/hicolor/scalable/apps/click.mmb2.hermarchy.svg &&
       echo 'packaging-check ok'" ;;
  smoke)
    # One container per step, so each step gets its own banner and a failure
    # stops the run (same order and fail-fast as the old single `&&` chain).
    steps=(
      "cargo fmt -p hermes-app -- --check"
      "cargo clippy -p hermes-app --all-targets -- -D warnings"
      "cargo test -p hermes-app"
      "scripts/check-color-literals.sh"
      "cargo run -q -p hermes-app -- --selftest"
      "cargo run -q -p hermes-app -- --chatsmoke"
      "cargo run -q -p hermes-app -- --sessionsmoke"
      "cargo run -q -p hermes-app -- --logssmoke"
      "cargo run -q -p hermes-app -- --cronsmoke"
      "cargo run -q -p hermes-app -- --kanbansmoke"
      "cargo run -q -p hermes-app -- --settingssmoke"
      "cargo run -q -p hermes-app -- --analyticssmoke"
    ) ;;
  bash|sh) logged=0 ;;
esac

# Run one step in a fresh container. PYTHONUNBUFFERED keeps python scripts
# line-by-line when stdout is a pipe; cargo and bash already flush per line.
# No `-t`: with a TTY, podman would merge stderr into stdout and add CRs,
# which would garble the tee'd log.
podman_step() {
  podman run --rm -i \
    ${net[@]+"${net[@]}"} \
    ${cargo_env[@]+"${cargo_env[@]}"} \
    --userns=keep-id \
    -e PYTHONUNBUFFERED=1 \
    -v "$root":/work:z \
    -v "$cache_vol":"$cache_mount" \
    -w "$workdir" \
    "$image" "$@"
}

# Steps: smoke gives a list of shell strings (run via bash -c); every other
# command is one step with its argv kept intact.
if [ "${#steps[@]}" -eq 0 ]; then
  steps=("$*")
  argv_mode=1
else
  argv_mode=0
fi

run_steps() {
  local total=${#steps[@]} n=0 step
  for step in "${steps[@]}"; do
    n=$((n + 1))
    printf '== [%d/%d] %s\n' "$n" "$total" "$step"
    if [ "$argv_mode" = 1 ]; then
      podman_step "$@" || return $?
    else
      podman_step bash -c "$step" || return $?
    fi
  done
}

if [ "${logged:-1}" = 0 ]; then
  # Interactive shell: no banner, no log, no tee (keeps the terminal attached).
  podman_step "$@"
  exit $?
fi

# Gate and smoke runs: stream to the terminal and the log at the same time.
# Log path: $HERMES_GATE_LOG, else /tmp/rh-run-<first word>.log (overwritten
# per run). The log always ends with EXIT=<code>. The caller's flock is
# unchanged: this script takes no lock.
logname="$(printf '%s' "$dispatch" | tr -c 'A-Za-z0-9._-' '_')"
log="${HERMES_GATE_LOG:-/tmp/rh-run-${logname}.log}"
set +e
run_steps "$@" 2>&1 | tee "$log"
code=${PIPESTATUS[0]}
set -e
echo "EXIT=$code" | tee -a "$log"
exit "$code"