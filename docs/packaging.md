# Packaging research (E5.1)

Scope: Omarchy install path and Arch PKGBUILD feasibility for the desktop app.
Docs-only. No code or build files were changed. Research date: 2026-10-15.
Sources are upstream URLs or local paths. "Unverified" means not checked by a
run or by a fetched source.

Sources used:
- OM = github.com/omacom/omarchy, branch `quattro` (fetched via raw.githubusercontent.com)
- AW = wiki.archlinux.org (fetched via curl)
- PODMAN = local podman run of docker.io/library/archlinux:latest (2026-10-15)
- LOCAL = this repo

Note: the `omacom/omarchy` tree was fetched through raw.githubusercontent.com.
The web_extract tool was unavailable (its backend is search-only), so the
omarchy.org manual pages were not read directly.

## Decisions (E5.2 to E5.8 must not re-decide these)

Updated 2026-10-16 by user answers: pkgname `rusty-hermes-desktop`, license `Apache-2.0`. Rows below carry the updated values.

| Topic | Decision | Basis |
|---|---|---|
| Artifact | Local `makepkg` output `rusty-hermes-desktop-<ver>-<rel>-x86_64.pkg.tar.zst`. No AUR submission and no online publishing. | User rule: never publish deliverables online. AUR is not needed for a local install. |
| pkgname | `rusty-hermes-desktop` | User decision 2026-10-16. Overrides the original `hermes-desktop`; the tarball and PKGBUILD names follow it. |
| Installed binary | `/usr/bin/hermes-app` | LOCAL: `crates/hermes-app/Cargo.toml` has no `[[bin]]`, so the binary name is the package name `hermes-app`. Omarchy also puts its own binaries in `/usr/bin` (OM `default/bash/envs`). |
| Read-only app data | `/usr/share/hermes-app/` (only if something needs it; none planned) | OM: Omarchy keeps its data under `/usr/share/omarchy` (OM `default/bash/env-bootstrap`). |
| User config and state | Unchanged from the code. The package never writes under `~/.config` or `~/.local/state`. | OM `default/themed` and `~/.config/omarchy` are user-owned locations. Package install scripts must not touch user config. |
| Desktop file | `/usr/share/applications/com.m57.rustyhermes.desktop` | AW Desktop_entries: system apps belong in `/usr/share/applications`. Name from the task (proposed, accepted). |
| Desktop file keys | `Exec=hermes-app`, `Icon=com.m57.rustyhermes`, `Type=Application`, `Categories=Utility;`, `StartupWMClass=com.m57.rustyhermes` (verify against the Qt `desktopFileName`) | AW Desktop_entries (`Exec=`, `Icon=` keys). |
| Icon | `/usr/share/icons/hicolor/scalable/apps/com.m57.rustyhermes.svg` | AW: hicolor is the fallback theme for app icons. The asset does not exist yet (LOCAL: no `*.svg`/`*.png` in the repo). This is an open question below. |
| App id / QML module | `com.m57.rustyhermes` (the QML module id, `crates/hermes-app/build.rs:16`). Use it as the app id and the desktop-file base name. | LOCAL build.rs. |
| Arch build image | `docker.io/library/archlinux:latest`. It is already present locally (image id `757718cecb34`) and `pacman -Sy` succeeds in it. | PODMAN. |
| Build user | Non-root user inside the container (makepkg refuses root). Container is the same podman pattern as `container/` (Fedora). | AW PKGBUILD / makepkg behaviour; podman-dev-containers skill. |
| makedepends | `rust` (provides `cargo`, `rustc`, `rustfmt`, `cargo-clippy`), `clang`, `lld`, `base-devel`, `pkgconf` | PODMAN package listing; AW Rust_package_guidelines (`makedepends=(cargo)`). |
| depends | `qt6-base`, `qt6-declarative`, `qt6-wayland`; `sqlite` and `openssl` come in through qt6-base but list them explicitly if the linker needs them. | PODMAN `pacman -Si` output. |
| checkdepends | `fontconfig`, `ttf-dejavu` (offscreen QML tests need glyphs) | LOCAL `container/Containerfile` comment; PODMAN versions exist. |
| QMAKE | PKGBUILD exports `QMAKE=/usr/bin/qmake6` | build.rs:7 uses env `QMAKE`, else `qmake` on PATH. Arch has no `/usr/bin/qmake`; only `qmake6` and `/usr/lib/qt6/bin/qmake`. PODMAN file listing. |
| Build commands | `prepare()`: `cargo fetch --locked --target host-tuple`. `build()`: `cargo build --frozen --release -p hermes-app` with `CARGO_TARGET_DIR=/build/makepkg-target` (the persistent private build volume, outside makepkg's srcdir, so dependencies survive across runs; never the shared cache volume). | AW Rust_package_guidelines. |
| pkgver / pkgrel | `pkgver` from `Cargo.toml` `[workspace.package] version` (currently `0.1.0`). `pkgrel=1`. | LOCAL `Cargo.toml`. |
| arch | `x86_64` only | OM `install/helpers/pacman.sh` lists aarch64 platforms that Omarchy supports. The app has only been tested on x86_64. aarch64 is an open question. |
| Omarchy install-time hook | None. Keep runtime detection (T10 theme adapter). Do not add a `theme-set.d` hook or a `themed/*.tpl` template at install time. | See the Omarchy facts below. |
| Omarchy launcher | No Omarchy-side step needed. A file in `/usr/share/applications` is found by XDG menus. (Inference: unverified on a live Omarchy box.) | OM `bin/omarchy-refresh-applications` copies only `$OMARCHY_PATH/applications/*.desktop`. |
| License field | `Apache-2.0`. Ship a `LICENSE` file with the package, copied from `../mobile/LICENSE` (read-only). User decision 2026-10-16. | User answer; mobile repo is Apache-2.0. |

## Facts with sources

### Q1. How Omarchy ships and installs apps

- Omarchy's own tools are pacman-installed. `omarchy-pkg-add` runs `sudo pacman -S --noconfirm --needed`. Source: OM `bin/omarchy-pkg-add`.
- AUR packages are installed with `yay -S --noconfirm --needed`. Source: OM `bin/omarchy-pkg-aur-add`.
- Omarchy's TUI pickers run `pacman -S` (official repos) and `yay -S aur/<pkg>` (AUR). Source: OM `bin/omarchy-pkg-install`, `bin/omarchy-pkg-aur-install`.
- Omarchy's base package list (`install/omarchy-base.packages`) includes `qt6-base`, `qt6-declarative`, `qt6-wayland`, `qt6-svg`, `qt6-multimedia`, `qt6-imageformats`, `hyprland`, `quickshell`, `base-devel`, `yay`, `mise-bin`, `uwsm`. It does NOT include `rust`, `cargo`, `clang`, or `lld`. Source: OM `install/omarchy-base.packages`. The Qt runtime is therefore present on Omarchy; the Rust toolchain is only needed at build time.
- Omarchy binaries and data: production installs put `omarchy-*` on PATH as `/usr/bin/omarchy-*` from the `omarchy` package; the data root is `OMARCHY_PATH=/usr/share/omarchy` (dev-link mode can override it). Sources: OM `default/bash/env-bootstrap` (lines 1-22), `default/bash/envs` (PATH comment).
- User-level PATH addition: `$HOME/.local/bin` is appended if it exists. Source: OM `default/bash/envs`.
- Omarchy's packaged `.desktop` launchers live in `$OMARCHY_PATH/applications/` and are copied into `~/.local/share/applications/` by `omarchy-refresh-applications`. Source: OM `bin/omarchy-refresh-applications`, `applications/*.desktop`.
- Upstream `omarchy` packaging repository and PKGBUILD: not fetched (the `omacom/omarchy` tree does not include one, and the Arch package page was not read). Unverified.

### Q2. Omarchy hooks and theme templates

- Theme templates: built-in templates are in `$OMARCHY_PATH/default/themed/*.tpl`. User templates are in `~/.config/omarchy/themed/*.tpl` and take priority. Source: OM `bin/omarchy-theme-set-templates` (lines 6-7, 435). Correction to the older note in `docs/protocol-notes.md`, which lists `config/omarchy/themed/*.tpl`. That path is only the sample directory in the repo (`config/omarchy/themed/alacritty.toml.tpl.sample`); the live user dir is `~/.config/omarchy/themed/`.
- Hook directories: `~/.config/omarchy/hooks/<name>.d/` with events `battery-low`, `font-set`, `post-boot`, `post-update`, `pre-refresh-pacman`, `theme-set`. Installed with `omarchy hook install <name> <script>`. Sources: OM `default/agents/skills/omarchy/hooks.md`, `config/omarchy/hooks/theme-set.d/show-theme-notification.sample`.
- The `theme-set` hook gets the theme slug as `$1`. Source: OM `config/omarchy/hooks/theme-set.d/show-theme-notification.sample`.
- Omarchy themes the Hermes CLI through `default/themed/hermes.yaml.tpl`. That is the agent's CLI skin, not this desktop app. It does not apply here. Source: OM `default/themed/hermes.yaml.tpl`.
- The theme state that T10 reads is `~/.local/state/omarchy/current/theme/colors.toml`. Source: OM `bin/omarchy-theme-set` (`CURRENT_THEME_PATH`), and the existing note in protocol-notes.
- Decision reason: a pacman package must not write to `~/.config/omarchy/`. Hooks and templates are user-owned and installed by the user. The existing runtime detection already reads the live state file, so an install-time hook would add a second source of truth. Revisit only if T10 polling is not enough (for example, if the app needs a push signal on theme change). In that case the upstream mechanism is `hooks/theme-set.d/`, and it is user-installed.

### Q3. Arch container and PKGBUILD feasibility

- Image: `docker.io/library/archlinux:latest` is already in local podman storage (image id `757718cecb34`, created 9 days before 2026-10-15). Source: PODMAN, `podman images`.
- `pacman -Sy` succeeds inside the container (exit 0). Source: PODMAN.
- Package versions seen in the Arch extra repo on 2026-10-15:
  - `qt6-base` 6.12.0-3
  - `qt6-declarative` 6.12.0-1
  - `qt6-wayland` 6.12.0-1
  - `rust` 1:1.99.0-1 (provides `cargo`, `rustc`, `rustfmt`, `cargo-clippy`, `clippy-driver`; `cargo` has no separate package)
  - `clang` 23.1.1-1, `lld` 23.1.1-1, `pkgconf` 3.0.7-1, `sqlite` 3.54.0-1, `openssl` 3.6.5-1, `fontconfig` 2:2.18.3-2, `ttf-dejavu` 2.37+18+g9b5d1b2f-8, `base-devel` 1-2, `git` 2.56.0-1, `gcc` 16.2.1+r23
  - Source: PODMAN, `pacman -Si`. Package file lists checked with `bsdtar -tf` on the downloaded `.pkg.tar.zst` files.
- Qt tools in `qt6-base`: `/usr/bin/qmake6`, `/usr/lib/qt6/bin/qmake`, `/usr/lib/qt6/bin/qmake6`, `/usr/lib/qt6/moc`, `/usr/lib/qt6/rcc`, `/usr/lib/qt6/uic`. There is no `/usr/bin/qmake`. Source: PODMAN file listing. This is why the PKGBUILD must set `QMAKE` (see decisions).
- Qt private headers are present: `/usr/include/qt6/QtCore/6.12.0/QtCore/private/qobject_p.h` is in `qt6-base`. So `qt6-base-private` does not exist as a separate package on Arch; the headers are in `qt6-base`. Source: PODMAN file listing. This matches the Fedora `qt6-qtbase-private-devel` need in `container/Containerfile`.
- `qt6-base` depends on `sqlite`, `openssl`, `libgl`, `mesa`, `wayland`, `libxkbcommon`, `fontconfig` and others. Source: PODMAN `pacman -Si qt6-base`.
- Feasibility conclusion: the Arch build deps all exist. `makepkg` was NOT run in this card (docs-only scope). The first real build is an E5 implementation card, and it should be treated as unverified until it passes.
- Rust packaging pattern: `makedepends=(cargo)`, `prepare()` runs `cargo fetch --locked --target host-tuple`, `build()` runs `cargo build --frozen --release` with `CARGO_TARGET_DIR=/build/makepkg-target`. Source: AW `Rust_package_guidelines` (fetched 2026-10-15).
- PKGBUILD fields: `license` is recommended; makepkg warns if it is missing. Arch uses SPDX identifiers. Each license needs an entry in `/usr/share/licenses/`. Source: AW `PKGBUILD` (section 3.4).
- Desktop entries: `desktop-file-validate` (from `desktop-file-utils`) checks the file. Installed system entries go in `/usr/share/applications`. Source: AW `Desktop_entries` (Validation and Installation sections).

### Q4. Names

- The Cargo package is `hermes-app` (`crates/hermes-app/Cargo.toml` `name = "hermes-app"`). It has no `[[bin]]` table, so the binary is `hermes-app`. Source: LOCAL `crates/hermes-app/Cargo.toml`, `Cargo.lock` line 612.
- The QML module id is `com.m57.rustyhermes`. Source: LOCAL `crates/hermes-app/build.rs:16`.
- No icon asset exists in the repo (no `*.svg`, `*.png`, or `*.desktop` tracked). Source: LOCAL `git ls-files`.
- No `applicationName`, `organizationDomain`, or `desktopFileName` is set in the Rust source. Source: LOCAL grep of `crates/hermes-app/src`.
- Whether `qml/` files are embedded in the binary or installed as files is not verified. The PKGBUILD should install only the binary, the desktop file, and the icon until a build shows otherwise.

### Q5. License

- Resolved 2026-10-16: Apache-2.0, same as the mobile repo. The LICENSE file is still to be added to `desktop/` by the E5.5 card (copied read-only from `../mobile/LICENSE`).
- At E5.1 time `desktop/` had no LICENSE or COPYING file (LOCAL `find` and `git log --all -- LICENSE` returned nothing).
- The sibling repo `../mobile/` is Apache-2.0 (`mobile/LICENSE`, `mobile/README.md` License section). This is evidence about the mobile repo only. It did not license the desktop app; the 2026-10-16 decision now applies Apache-2.0 to the desktop app, and the LICENSE text may be copied from it verbatim.

## Open questions (for the user)

1. RESOLVED 2026-10-16: license is Apache-2.0 (see the decisions table). The PKGBUILD sets `license=('Apache-2.0')` and ships the LICENSE file.
2. Icon asset. No icon exists. Who supplies the SVG (and PNG fallback sizes if needed), or should E5 use a placeholder?
3. aarch64. Omarchy supports aarch64 platforms. Is the desktop app in scope for aarch64, or x86_64 only for now?
4. Binary name. This card proposes `/usr/bin/hermes-app`. Confirm, or rename the Cargo package (`hermes-desktop`?) before the first build.

## Not done in this card

- No `makepkg` run and no build. This is docs-only per the card.
- No file under `container/`, `scripts/`, `Cargo.*`, or `crates/` was changed.
- The `omarchy.org` manual pages were not read (web_extract backend unavailable). The `omacom/omarchy` repo tree and raw files were read instead.

## E5.6 outcome

Branch taken: documented no-op. No install adapter, no `packaging/omarchy/` files, no `omarchy-adapter` subcommand in `container/run.sh`.

Why: the E5.1 decision table (above) sets "Omarchy install-time hook: None. Keep runtime detection (T10 theme adapter)." and "Omarchy launcher: no Omarchy-side step needed." Nothing in the package needs install-time wiring on Omarchy hosts. The task card's own rule says a "no hook" decision completes as a documented no-op with no code.

Consequences for the package:
- The PKGBUILD (E5.5) installs only `/usr/bin/hermes-app`, the desktop file in `/usr/share/applications`, the hicolor icon, and the LICENSE. It has no Omarchy-specific install step.
- The runtime theme adapter (T10) reads `~/.local/state/omarchy/current/theme/colors.toml` at run time. Its parsing and fallback are unchanged.
- The package never writes under `~/.config/omarchy`, `~/.local/state/omarchy`, or `~/.config`/`~/.local/state` in general.
- Reopen this decision only if T10 polling proves insufficient. The mechanism would then be a user-installed `theme-set.d` hook, not a package-time write.

Not verified: the desktop file being picked up by Omarchy's menu on a live Omarchy host. This rests on XDG menu behaviour (see the Omarchy launcher row above) and is still unverified.

## E5.7 release chain

One entry point chains the packaging steps and stops before any publication.

    container/run.sh release-dry-run     # self-check, then the chain at the Cargo.toml version
    scripts/release.sh <version>         # the same chain, version must equal Cargo.toml
    scripts/release.sh <version> --write # also copies the planned files into packaging/arch/
    scripts/release.sh --self-check      # proves the mismatch and dirty-tree refusals

Steps: release build and tarball (`container/run.sh tarball`, podman) ->
`sha256sum -c dist/SHA256SUMS` -> planned PKGBUILD in `dist/release/PKGBUILD`
(pkgver, pkgrel reset to 1 on a version change; sha256sums stays `SKIP`, see
E5.5 rework below) ->
planned `.SRCINFO` from `makepkg --printsrcinfo` in the Arch image
(`dist/release/.SRCINFO`) -> diff printed.

Guarantees: dry-run is the default. The script never creates git tags, commits,
pushes, uploads, or writes to a remote. The only repo file it can touch is
`packaging/arch/` and only with `--write`; nothing is committed. A dirty tree is
refused unless `--allow-dirty`, because the sha256 must match a commit.
Outputs are under `dist/` (gitignored).

## E5.5 rework: Arch package builds from source

The first E5.5 package repackaged the E5.3 tarball, whose binary was built
against Fedora Qt 6.11.2. Arch's qt6-base is 6.12.0 and the binary does not
start there, so the package now compiles hermes-app inside the Arch image.

    container/run.sh pkgbuild      # makepkg -s in the Arch image, then namcap
    container/run.sh install-smoke # tarball leg, then pacman leg

How the build works:
- `container/pkgbuild-inside.sh` archives the working tree (`git ls-files
  --cached --others --exclude-standard`) into `packaging/arch/`
  `rusty-hermes-desktop-<pkgver>-src.tar.gz`, which makepkg picks up by name.
  The archive is removed on exit (gitignored).
- PKGBUILD `prepare()`: `cargo fetch --locked`. `build()`: `QMAKE=/usr/bin/qmake6
  cargo build --frozen --release -p hermes-app`. Cargo home is `/build/cargo`
  and the target dir is inside the makepkg srcdir, both in the private volume
  `rusty-hermes-arch-build`.
- `sha256sums=('SKIP')`: the source archive is regenerated per run, so it has
  no stable checksum. The release chain therefore no longer pins a sha.
- The payload is unchanged (5 files). `options=('!debug' '!lto')`.

Pitfall found on the rework: makepkg's `lto` option adds `-flto` to
CFLAGS/CXXFLAGS. The sqlite and cxx-qt C/C++ objects then become GCC LTO
bytecode (`.gnu.lto_*` sections), which lld cannot resolve. The link fails
with undefined `sqlite3_errstr` and `rust$cxxqtlib1$...` symbols, even though
both archives are present in the rlibs. Hence `!lto`. Arch's rust packaging
guidance has the same advice for crates with C deps.

Verified in podman, 2026-10-16:
- `container/run.sh pkgbuild` green: cargo compiled hermes-app from source
  (log: "Compiling hermes-app"), the payload is the 5 expected files, namcap
  has 0 E: lines, and `.SRCINFO` matches `makepkg --printsrcinfo`.
- `container/run.sh install-smoke-pacman` green: the installed
  `/usr/bin/hermes-app --selftest` exits 0 on Arch qt6-base (62 checks);
  desktop-file-validate passes; `pacman -R` leaves no residue.

Also changed in this rework:
- `install-smoke-pacman.sh` step 9 now checks regular files only. Pacman's own
  scratch activity changes the mtime of `/tmp` itself, which the old check
  reported as a write outside the temp root. No file was written.
- `scripts/release.sh` plans `sha256sums=('SKIP')` and no longer greps for the
  tarball sha. The tarball step still runs and `SHA256SUMS` is still checked.

Not verified: a live Arch or Omarchy desktop session (only the offscreen
selftest ran). The desktop file reports `Categories=Utility;Network;`, which
validates with a hint that the app may appear twice in menus.

