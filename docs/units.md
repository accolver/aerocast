# Offline unit conversions

Type a quantity followed by `in`, `to`, or `into` and a target unit in the
launcher. `builtin.calc` evaluates these locally. Use `12 in in feet` when
the first `in` means inches. Decimal quantities use a period.

| Query | Display |
| --- | --- |
| `6'2" in cm` | 187.96 cm |
| `187.96 cm to feet and inches` | 6′ 2″ |
| `1.5rem in px` | 24 px |
| `24px to em at 12px` | 2 em |
| `300px to inches at 300ppi` | 1 in |
| `1h30m in minutes` | 90 min |
| `1:02:03.5 to seconds` | 3723.5 s |
| `5:00 min/km to km/h` | 12 km/h |
| `8 mph to min/mi` | 7:30 min/mi |
| `1 TB at 100 Mbps` | 22 h 13 min 20 s |
| `1 GiB @ 2 MiB/s in seconds` | 512 s |
| `1 m³/h to L/min` | 16.6667 L/min |
| `30 mpg to L/100km` | 7.8405 L/100km |
| `30 mpg UK to L/100km` | 9.416 L/100km |

- **Height:** Feet and inches accept straight quotes, primes, or words
  (`6 ft 2 in`). Mixed output copies decimal feet.
- **CSS and print:** `em` and `rem` default to 16 px. Change **REM / EM Base**
  in **Settings → Calculator** (1–512 px), or specify the applicable
  parent or root font size with `at 20px`. Physical lengths use 96 px per
  inch unless overridden with `at 300ppi` or `@ 300dpi`. A point is 1/72 inch.
- **Durations:** Write components largest first. `m` means minutes in
  `1h30m` and `2m30s`, but metres on its own. Clock input is `mm:ss` or
  `hh:mm:ss`. Use `to hms` for clock output. Hours can exceed 24.
- **Pace:** `5.5 min/km` and `5:30/km` mean the same pace. Minute paces
  display to the nearest second and copy decimal minutes. Use `s/km` or
  `s/mi` for seconds.
- **Transfer time:** `Mbps` is megabits per second; `MB/s` or `MBps` is
  megabytes per second. `GB` is decimal and `GiB` binary. Time assumes a
  constant rate without overhead. Mixed time displays copy total seconds.
- **Flow and fuel:** Combine volume and time with `/` or `per`. Shortcuts
  include `gpm`, `lpm`, `cfm`, and `cfs`. Gallons and `mpg` are US customary;
  use `imp gal` and `mpg UK` for imperial gallons. Fuel conversions also
  accept `km/L`, `mi/L`, and `gal/100mi`.
