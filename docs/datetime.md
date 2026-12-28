# Date & Time

Type an expression directly in AeroCast search. **Enter** copies the answer;
**Mod+Enter** pastes it. `builtin.datetime` works offline, using AeroCast’s
wall clock and the system time zone at plugin startup.

| Try | Result |
| --- | --- |
| `now`, `time in Tokyo`, `now in UTC+05:30` | Date, 24-hour clock and UTC offset |
| `5pm NYC in London`, `3pm EST to PST` | The same instant in the destination zone |
| `2026-07-01 17:30 New York to London` | A conversion for a specific date |
| `next Friday`, `last Monday`, `tomorrow` | Weekday and date; copies `YYYY-MM-DD` |
| `days until Christmas`, `days since 2024-01-01` | Calendar days; copies the number |
| `days between 2024-02-28 and 2024-03-01` | `2 days` (end minus start) |
| `90 days from today`, `now + 45 days`, `2 weeks ago` | A calendar date |
| `11:30pm + 2h`, `noon - 45 minutes`, `in 30 minutes` | A clock reading including the date |
| `1700000000 to date` | `2023-11-14T22:13:20Z` |
| `now to unix`, `2026-01-01 to timestamp` | Unix seconds; dates start at local midnight |

City names use daylight-saving rules from Jiff’s local IANA data. Supported
names include New York (`NYC`, `ET`), Los Angeles (`LA`, `PT`), Chicago,
Denver, London, Paris, Berlin, Dubai, Kolkata, Singapore, Tokyo, Sydney and
Auckland. Their IANA names, such as `America/New_York`, also work. Use `local`
for your system zone. Abbreviations like `EST` (UTC−05:00), `PST` (UTC−08:00)
and `IST` (UTC+05:30) are fixed offsets all year.

An omitted source zone means local time. An omitted date means today **in the
source zone**. A clock reading that occurs twice or never during a daylight-saving
transition gives no answer; specify a fixed offset to disambiguate.

Bare weekdays include today, while `next` and `last` skip today. Christmas,
Halloween and New Year's Day roll forward for `until` and backward for `since`.
Calendar arithmetic accepts whole days, weeks, months and years; the day clamps
to the last valid date of the target month. Hours, minutes and seconds count
elapsed time. Unix inputs use seconds, except that 13 digits mean milliseconds.
