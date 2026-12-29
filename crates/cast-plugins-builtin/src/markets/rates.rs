use super::*;
use cast_calc::currency::Table;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
struct Snapshot {
    table: Table,
    data: Value,
    attempted: Option<String>,
}

#[derive(Default)]
struct State {
    mode: String,
    font_px: Option<u16>,
    disable_crypto: bool,
    loaded: OnceLock<Option<PathBuf>>,
    snapshot: Mutex<Snapshot>,
}

#[derive(Clone, Default)]
pub struct Rates(Arc<State>);

fn today() -> String {
    jiff::Timestamp::now()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date()
        .to_string()
}

fn reference(data: &Value, today: &str) -> Option<Table> {
    let date = data["date"].as_str()?;
    if data["base"] != "EUR"
        || http::decimal(&data["amount"])? != Decimal::ONE
        || date.len() != 10
        || date.parse::<jiff::civil::Date>().ok()?.to_string() != date
        || date < cast_calc::currency::RATE_DATE
        || date > today
    {
        return None;
    }
    Table::from_eur(date.into(), |code| http::decimal(&data["rates"][code]))
}

const MAX_CACHE: u64 = 65536;

fn read(path: &Path) -> Option<Value> {
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = vec![];
    file.take(MAX_CACHE + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_CACHE {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn write(path: &Path, data: &Value) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(data)?;
    if bytes.len() as u64 > MAX_CACHE {
        return Err(std::io::Error::other("rate cache too large"));
    }
    std::fs::create_dir_all(path.parent().expect("cache directory"))?;
    let temp = path.with_extension(format!("{}.tmp", jiff::Timestamp::now().as_nanosecond()));
    let mut file = std::fs::File::create_new(&temp)?;
    let result = file
        .write_all(&bytes)
        .and_then(|()| std::fs::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

impl Rates {
    pub(super) fn configured(config: &AeroCastConfig) -> Self {
        let mode = config.search.currency_refresh.as_str();
        let prefs = config.plugin_overrides.get("builtin.calc");
        let rates = Self(Arc::new(State {
            mode: if matches!(mode, "daily" | "manual") {
                mode.into()
            } else {
                String::new()
            },
            font_px: prefs
                .and_then(|p| p.preferences.get("rem-base"))
                .and_then(|s| s.parse().ok())
                .filter(|n| (1..=512).contains(n)),
            disable_crypto: !config.is_plugin_enabled("builtin.stocks"),
            ..State::default()
        }));
        if !rates.enabled() {
            return rates;
        }
        let loader = rates.clone();
        let _ = std::thread::Builder::new()
            .name("fx-cache".into())
            .spawn(move || {
                loader.load();
            });
        rates
    }

    fn load(&self) -> Option<&Path> {
        self.0
            .loaded
            .get_or_init(|| {
                let path = dirs::cache_dir()?.join("aerocast/rates-v1.json");
                self.restore(&path, &today());
                Some(path)
            })
            .as_deref()
    }

    fn restore(&self, path: &Path, today: &str) {
        let Some(data) = read(path) else { return };
        let mut snapshot = Snapshot::default();
        if let Some(table) = reference(&data["fx"], today) {
            snapshot.table = table;
            snapshot.data["fx"] = data["fx"].clone();
            if data["checked"].as_str() == Some(today) {
                snapshot.attempted = Some(today.into());
                snapshot.data["checked"] = data["checked"].clone();
            }
        }
        if let Some(quotes) = data["crypto"].as_object() {
            for (code, value) in quotes {
                if coin(code) == Some(code.as_str())
                    && http::decimal(&value["price"]).is_some()
                    && let Some(time) = value["time"].as_i64()
                    && time > 0
                    && time <= jiff::Timestamp::now().as_second()
                {
                    snapshot.data["crypto"][code] = value.clone();
                }
            }
        }
        *self.0.snapshot.lock().unwrap() = snapshot;
    }

    pub(super) fn enabled(&self) -> bool {
        !self.0.mode.is_empty()
    }

    fn save(&self) -> bool {
        if !self.enabled() {
            return false;
        }
        let data = self.0.snapshot.lock().unwrap().data.clone();
        self.load().is_some_and(|path| write(path, &data).is_ok())
    }

    // Called exclusively on the search lane, never from inline evaluation.
    pub(super) fn refresh(&self, manual: bool, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
        if !self.enabled() {
            return if manual {
                Err("Set search.currency-refresh to manual or daily to refresh rates".into())
            } else {
                Ok(())
            };
        }
        self.load();
        let day = today();
        if !manual
            && (self.0.mode != "daily"
                || self.0.snapshot.lock().unwrap().attempted.as_ref() == Some(&day))
        {
            return Ok(());
        }
        let result = http::get("https://api.frankfurter.dev/v1/latest", None, cancelled);
        if cancelled() {
            return Err("Cancelled".into());
        }
        let mut snapshot = self.0.snapshot.lock().unwrap();
        snapshot.attempted = Some(day.clone());
        let data = result?;
        let table = reference(&data, &day)
            .filter(|t| t.date() >= snapshot.table.date())
            .ok_or("Invalid or older ECB rates; keeping previous rates")?;
        snapshot.table = table;
        snapshot.data["fx"] = data;
        snapshot.data["checked"] = Value::String(day);
        drop(snapshot);
        if !self.save() {
            return Err("Rates updated in memory; could not save offline cache".into());
        }
        Ok(())
    }

    pub(super) fn table(&self) -> Table {
        self.0.snapshot.lock().unwrap().table.clone()
    }

    pub(super) fn remember(&self, code: &str, price: Decimal, timestamp: i64) {
        let mut snapshot = self.0.snapshot.lock().unwrap();
        if snapshot.data["crypto"][code]["time"]
            .as_i64()
            .is_some_and(|t| t >= timestamp)
        {
            return;
        }
        snapshot.data["crypto"][code] =
            serde_json::json!({"price":price.to_string(),"time":timestamp});
        drop(snapshot);
        self.save();
    }

    pub fn eval(
        &self,
        query: &str,
        _wall_now: SimWallTime,
        default: &str,
    ) -> Option<cast_calc::CalcResult> {
        let input = query.trim();
        if input.len() > 256 {
            return None;
        }
        let snapshot = self.0.snapshot.lock().unwrap();
        if let Some(answer) = (if self.0.disable_crypto {
            None
        } else {
            crypto(input, default, &snapshot)
        })
        .or_else(|| snapshot.table.eval(input, default))
        {
            return Some(answer);
        }
        drop(snapshot);
        // A conversion that overflowed using current rates must not silently
        // retry against the older, bundled table.
        cast_calc::eval_with_defaults(query, default, self.0.font_px.unwrap_or(16))
            .filter(|r| r.category != "Currency")
    }
}

fn crypto(input: &str, default: &str, snapshot: &Snapshot) -> Option<cast_calc::CalcResult> {
    let tokens: Vec<_> = input.split_whitespace().collect();
    let (lhs, target) = match tokens.as_slice() {
        [lhs @ .., op, code] if op.eq_ignore_ascii_case("to") || op.eq_ignore_ascii_case("in") => {
            (lhs, *code)
        }
        lhs => (lhs, default),
    };
    let (amount, source) = match lhs {
        [code] => (Decimal::ONE, *code),
        [amount, code] => (Decimal::from_str_exact(amount).ok()?, *code),
        _ => return None,
    };
    let code = coin(source)?;
    let quote = &snapshot.data["crypto"][code];
    let price = http::decimal(&quote["price"])?;
    let time = jiff::Timestamp::from_second(quote["time"].as_i64()?).ok()?;
    let target = snapshot.table.lookup(target)?;
    let value = convert(
        amount.checked_mul(price)?,
        snapshot.table.lookup("USD")?,
        target,
    )?;
    let mut expression = format!("{amount} {code} · Yahoo {time}");
    if target.code != "USD" {
        expression.push_str(&format!(" · ECB {}", snapshot.table.date()));
    }
    Some(cast_calc::CalcResult {
        expression,
        formatted: format!("{value} {}", target.code),
        copy_value: value,
        category: "Cryptocurrency".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_is_offline_and_manual_refresh_requires_opt_in() {
        let rates = Rates::default();
        assert!(rates.refresh(false, &|| panic!("no request")).is_ok());
        assert!(rates.refresh(true, &|| panic!("no request")).is_err());
        assert!(rates.0.loaded.get().is_none());
    }

    #[test]
    fn daily_skips_completed_checks_and_cancellation_does_not_consume_retry() {
        let state = State {
            mode: "daily".into(),
            ..State::default()
        };
        state.loaded.set(None).unwrap();
        let rates = Rates(Arc::new(state));
        assert!(rates.refresh(false, &|| true).is_err());
        assert!(rates.0.snapshot.lock().unwrap().attempted.is_none());
        rates.0.snapshot.lock().unwrap().attempted = Some(today());
        rates
            .refresh(false, &|| panic!("duplicate request"))
            .unwrap();
    }

    #[test]
    fn disk_restores_a_complete_snapshot_or_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rates.json");
        let day = "2026-12-27";
        let mut data = serde_json::json!({
            "checked":day, "fx":{"base":"EUR","amount":"1","date":"2026-12-25"},
            "crypto":{"ETH":{"price":"2000","time":1700000000}}
        });
        for c in cast_calc::currency::ALL {
            if c.code != "EUR" {
                data["fx"]["rates"][c.code] = "1.25".into();
            }
        }
        write(&path, &data).unwrap();
        let rates = Rates::default();
        rates.restore(&path, day);
        assert_eq!(
            rates.0.snapshot.lock().unwrap().attempted.as_deref(),
            Some(day)
        );
        assert_eq!(
            rates.eval("EUR", SimWallTime(0), "USD").unwrap().formatted,
            "1.25 USD"
        );
        assert_eq!(
            rates.eval("ETH", SimWallTime(0), "EUR").unwrap().formatted,
            "1600 EUR"
        );
        data["fx"]["rates"]["GBP"] = "0".into();
        write(&path, &data).unwrap();
        rates.restore(&path, day);
        assert_eq!(rates.table().date(), cast_calc::currency::RATE_DATE);
        assert!(rates.0.snapshot.lock().unwrap().attempted.is_none());
        std::fs::write(&path, b"broken").unwrap();
        assert!(read(&path).is_none());
    }
}
