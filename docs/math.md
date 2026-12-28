# Natural language math

Type a calculation directly into AeroCast. `builtin.math` works offline. **Enter**
copies the main answer; **Mod+Enter** pastes it. Extra details such as the total
after a tip appear in the subtitle and aren't copied.

Use digits, a decimal point and optional thousands separators (`1,200.50`).
You can start a question with `what is`, `how much is` or `calculate`. The
phrases are case-insensitive. Ordinary arithmetic like `2+2`, `sqrt(9)` and
`8 % 3` (remainder) stays with the standard calculator.

## Percentages

| Query | Answer |
| --- | --- |
| `What is 12.5 percent of $1,200?` | `150` |
| `20% off 79.95` | `63.96` |
| `150+10%` | `165` |
| `decrease 200 by 12%` | `176` |
| `30 is 15% of what?` | `200` |
| `20 is what percentage of 80?` | `25%` |
| `3 out of 8` | `37.5%` |
| `percent change from 100 to 80` | `-20%` |
| `percent between 90 and 110` | `20%` |

**Change** is directional: the difference divided by the magnitude of the
starting value. **Percent between** (or `percent difference between`) is
symmetric: the absolute difference divided by the mean of the two magnitudes.
Both return no answer for a zero denominator.

## Bills and interest

| Query | Copied value | Meaning |
| --- | --- | --- |
| `15% tip on 80` | `92` | Total, with tip shown separately |
| `tip 18% on 50` | `9` | Tip only |
| `tax 8.25% on 100` | `8.25` | Tax only |
| `50 with 18% tip` | `59` | Total |
| `split 100 between 3 people` | `33.33` | Per person |
| `100 with 20% tip and 8% tax split 4 ways` | `32` | Per person, including both charges |
| `simple interest on 1000 at 5% for 2 years` | `100` | Interest earned |
| `compound interest on 1000 at 5% for 2 years` | `1102.5` | Ending balance |
| `compound 1000 at 12% for 1 year monthly` | `1126.83` | Ending balance |

Tip and tax both use the original bill. Bill and interest answers round to the
nearest cent, with midpoint ties rounded away from zero. Shares round
individually, so their sum may differ from the bill by a few cents. A leading
currency symbol labels an amount; it doesn't trigger currency conversion.

Interest rates are annual. Use years or months for the duration. Compound
interest defaults to yearly; add `quarterly`, `monthly` or `daily` (365 periods
per year) for other intervals. The duration must cover whole compounding periods.

## Fractions, arithmetic and functions

- `simplify 21/63` → `1/3`, `0.375 as a fraction` → `3/8`,
  `12.5% to fraction` → `1/8`, `3/4 as percent` → `75%`,
  `5/8 to decimal` → `0.625`, `3/4 of 80` → `60`.
- `2 plus 3 times 4` → `14`, `subtract 3 from 9` → `6`,
  `20 divided by 5` → `4`, `4 squared` → `16`, `cube root of -8` → `-2`.
- `sin(π/2)` → `1`, `cos 60 degrees` → `0.5`. Trigonometric functions use
  radians unless you specify degrees, as in `sin(30°)`. Also available:
  `tan`, `asin`, `acos`, `atan`, `degrees`, `radians`.
- `log(81,3)` → `4`, `5!` → `120`, `round(hypot(3,4) / 3, 2)` → `1.67`.
  `log` defaults to base 10. Other functions include `ln`, `log2`, `log10`,
  `exp`, `pow`, `sqrt`, `cbrt`, `abs`, `ceil`, `floor`, `gcd` and `lcm`.
- `median of 5, 2, 3 and 4` → `3.5`, `mean(1, 2, max(3, 6))` → `3`.
  Also try `sum`, `average` and `min`. Commas inside calls separate arguments.

Scientific functions use floating-point approximations. Queries exceeding 256
bytes, unsupported phrases, invalid domains and numeric overflow produce no
inline answer.
