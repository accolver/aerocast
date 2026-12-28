# Number format and precision

Open **Number Format & Precision** in AeroCast. Choose a separator style or
type a number from `0` to `28` to preview that many decimal places. Press
Enter to save the selected setting. Reopen the command to change the other
setting. **Current** marks the active choices.

Settings affect calculator results, converted amounts, currency rates and
stock prices. Copy and paste use the original value, including any digits
hidden by rounding. Units and currency codes stay on screen. Programmer
base conversions keep their original notation.

You can also set both preferences as strings in `~/.aerocast.toml`:

```toml
[plugins."builtin.numbers".preferences]
format = "eu"
precision = "2"
```

With these settings, `12345.675` displays as `12.345,68`. Fixed precision
rounds halfway values away from zero and pads with zeros when necessary.
It cannot recover digits already rounded by a conversion or quote provider.
Use `"auto"` for the original number of decimal places.

| `format` | Example with automatic precision |
| --- | --- |
| `"plain"` | `12345.675` |
| `"us"` | `12,345.675` |
| `"eu"` | `12.345,675` |
| `"space"` | `12 345,675` |

Missing or invalid preferences fall back individually to `"plain"` and
`"auto"`. These defaults preserve the original display.
