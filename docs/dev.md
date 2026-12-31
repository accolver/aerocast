# Developer tools

Type an operation and its input into AeroCast search. Press Enter on the inline answer to copy it. All conversions run locally.

On Windows, run **Pick Color from Screen** and click a pixel to copy its
`#RRGGBB` value. Right-click or press Escape to cancel. The crosshair
automatically closes after 30 seconds, on focus loss or when you lock the PC.

| Search | Result |
| --- | --- |
| `format json {"items":[1,2]}` | Two-space indentation, preserving key order and number spelling |
| `validate json {"a":1}` | `Valid JSON` or a parse error with its location |
| `base64 encode Hi` | `SGk=` |
| `base64 decode SGk=` | `Hi` |
| `url encode a + b` | `a%20%2B%20b` |
| `url decode a%20b` | `a b` |
| `cron */15 * * * *` | Every 15 minutes |
| `cron 0 9 * * MON-FRI` | At 09:00 on Monday through Friday |
| `#FF5733 to RGB` | `rgb(255, 87, 51)` |
| `rgb(255, 87, 51) to hex` | `#FF5733` |
| `#0f0 to hsl` | `hsl(120, 100%, 50%)` |

**Generate UUID** copies a fresh version 4 UUID on activation. **Color Picker** opens a searchable palette. Enter a custom `#RGB`, `#RRGGBB`, `rgb(r, g, b)` or `hsl(h, s%, l%)` value, then choose Copy HEX, RGB or HSL. HSL output rounds to whole degrees and percentages.

Base64 uses the standard padded alphabet. URL encoding targets a single component; decoding keeps literal `+` signs. Both decoders require UTF-8 text. Cron accepts five Unix fields (minute, hour, day of month, month, weekday), lists, ranges, wildcard or range steps, and three-letter weekday and month names. Sunday is 0 or 7.

When clipboard access is enabled, activating a JSON, encoding or cron command reads eligible plain text and replaces it with the result. Validate JSON only reports status. Failed transformations leave the clipboard intact. With clipboard access off, the commands show examples. Inline queries are limited to 4 KiB, clipboard and pipeline inputs to 1 MiB, and cron expressions to 256 bytes.
