# Themes of Lag CLI

    lag-cli theme                # the themes there are
    lag-cli theme winter         # choose one
    lag-cli theme new mine       # a new one from the theme in use, chosen at once

Lag's own: `dark`, `light`, `winter` (with falling snow, until 10 January 2027) and `terminal`, which uses the colours of the
terminal itself.

A theme of your own is a text file, `mine.toml`, in the folder that `lag-cli help` names in its last line. Save it
while Lag CLI is open and it shows the change within a second. A mistake is named under the clips, and the last good
theme stays. To share a theme, send the file.

## What a theme can say

Every line may be left out: it stays as in the theme named in `base`.

| Line | Means |
|---|---|
| `name` | The name shown in the settings |
| `base` | The theme it starts from: `dark`, `light`, `winter` or `terminal` |
| `[style]` `bar` | Two signs: the full and the empty part of the replay buffer |
| `rule`, `pointer`, `dot` | The separator, the selected line, the recording status |
| `star`, `mark` | A favorite, a clip selected for merging |
| `effect` | `snow` or `none` |
| `[colors]` `background`, `text`, `dim` | The window, the main and the secondary text |
| `accent`, `accent2` | Keys and highlights; the buffer's bar goes from the first to the second |
| `line`, `selection` | Separators, the ground of the selected line |
| `recording`, `success`, `warning` | Status colours |

A colour is `"#RRGGBB"` or `"default"`, the terminal's own. Terminals without 24-bit colour get the nearest of the 256
they have, and with `NO_COLOR` set there are none.
