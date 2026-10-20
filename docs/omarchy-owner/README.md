# Owner's live Omarchy 4.0.6 theme state (2026-10-20)

Verbatim copies from the owner's machine, `~/.local/state/omarchy/current/theme/`.
Use them as test fixtures / reference. Also from that host:

- `hyprctl getoption decoration:rounding` -> `int: 0` (square corners)
- `hyprctl getoption general:border_size` -> `int: 0`
- `theme/` also contains alacritty.toml, kitty.conf, ghostty.conf, hermes.yaml, … (not copied).

`colors.toml` here is the full file. `shell.toml` is the generated Omarchy shell style (font base-size, control state
tokens with fill/border alphas, popups/menu/tooltip surfaces; `hyprland.active-border*` references resolve to the
`[hyprland]` section).
