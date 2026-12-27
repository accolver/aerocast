//! Search views keep stock queries out of ordinary launcher searches.
use super::*;
use cast_calc::currency::{ALL, Currency, RATE_DATE, convert, lookup};
use rust_decimal::Decimal;
use serde_json::Value;

pub(super) enum Market {
    Currencies(String),
    Stocks(String),
}

fn action(id: &str, title: &str) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: Some("Enter".into()),
        destructive: false,
        section: None,
    }
}

impl Market {
    fn details(&self) -> (&'static str, &'static str, &'static str, &str) {
        match self {
            Self::Currencies(code) => (
                "builtin.currencies",
                "Search Currencies",
                "Currency name or code",
                code,
            ),
            Self::Stocks(code) => (
                "builtin.stocks",
                "Search Stocks",
                "Company or ticker on Yahoo Finance",
                code,
            ),
        }
    }

    fn command(&self) -> CatalogEntry {
        let (id, title, hint, code) = self.details();
        CatalogEntry {
            plugin_id: PluginId::new(id),
            stable_key: StableCommandKey::new(id, "search"),
            title: title.into(),
            subtitle: Some(format!("{hint} · Prices in {code}")),
            keywords: match self {
                Self::Currencies(_) => vec!["currency".into(), "exchange rates".into()],
                Self::Stocks(_) => vec!["shares".into(), "ticker".into()],
            },
            category: "Command".into(),
            priority: 10,
            icon: IconSpec::Badge {
                text: match self {
                    Self::Currencies(_) => "FX",
                    Self::Stocks(_) => "ST",
                }
                .into(),
                accent: "#6366F1".into(),
            },
            actions: vec![action("search", title)],
            payload: BTreeMap::new(),
        }
    }

    fn row(&self, symbol: &str, subtitle: String, value: String) -> CatalogEntry {
        CatalogEntry {
            title: format!("{symbol} = {value} {}", self.details().3),
            subtitle: Some(subtitle),
            actions: vec![action("copy", "Copy Value")],
            payload: BTreeMap::from([("value".into(), value)]),
            ..self.command()
        }
    }
}

impl BuiltinPlugin for Market {
    fn manifest(&self) -> PluginManifest {
        let (id, title, hint, _) = self.details();
        builtin_manifest(
            id,
            title,
            hint,
            vec![CommandContribution {
                id: "search".into(),
                title: title.into(),
                subtitle: self.command().subtitle,
                mode: CommandMode::View,
                keywords: self.command().keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![self.command()]
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key == &self.command().stable_key && action == "search").then_some(self.details().2)
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        let query = query.trim();
        if query.is_empty() || limit == 0 || cancelled() {
            return Ok(vec![]);
        }
        if query.len() > 128 || query.chars().any(char::is_control) {
            return Err("Enter a shorter name or symbol".into());
        }
        let target = lookup(self.details().3).ok_or("Unsupported default currency")?;
        match self {
            Self::Currencies(_) => {
                let q = query.to_lowercase();
                Ok(ALL
                    .iter()
                    .filter(|c| {
                        c.code.to_lowercase().contains(&q) || c.name.to_lowercase().contains(&q)
                    })
                    .take(limit)
                    .filter_map(|c| {
                        Some(self.row(
                            &format!("1 {}", c.code),
                            format!("{} · ECB {RATE_DATE}", c.name),
                            convert(Decimal::ONE, c, target)?,
                        ))
                    })
                    .collect())
            }
            Self::Stocks(_) => self.stocks(query, target, limit, cancelled),
        }
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        if let Some(placeholder) = self.search_placeholder(key, action) {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        if key == &self.command().stable_key
            && action == "copy"
            && let Some(value) = payload.get("value")
        {
            return PluginActionOutcome::CopyToClipboard {
                text: value.clone(),
                concealed: false,
                hud: Some("Value copied".into()),
                hide_overlay: true,
            };
        }
        PluginActionOutcome::Error("Unknown market action".into())
    }
}

// Only called on the daemon's bounded background search lane.
fn yahoo(path: &str, query: Option<&str>) -> Result<Value, String> {
    let mut curl = Command::new("curl");
    curl.args([
        "-q",
        "--fail",
        "--silent",
        "--globoff",
        "--max-time",
        "4",
        "--max-filesize",
        "262144",
        "--user-agent",
        "Mozilla/5.0 AeroCast",
    ]);
    if let Some(query) = query {
        curl.args(["--get", "--data-urlencode", &format!("q={query}")]);
    }
    let output = curl
        .arg(format!("https://query1.finance.yahoo.com/{path}"))
        .output()
        .map_err(|_| "Install curl to search Yahoo Finance")?;
    if !output.status.success() {
        return Err("Could not reach Yahoo Finance. Try again later.".into());
    }
    serde_json::from_slice(&output.stdout).map_err(|_| "Invalid Yahoo Finance response".into())
}

impl Market {
    fn stocks(
        &self,
        query: &str,
        target: &Currency,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        let results = yahoo("v1/finance/search?quotesCount=10&newsCount=0", Some(query))?;
        let quotes = results["quotes"]
            .as_array()
            .ok_or("Invalid stock search response")?;
        let mut rows = vec![];
        for symbol in quotes
            .iter()
            .filter(|q| q["quoteType"] == "EQUITY")
            .filter_map(|q| q["symbol"].as_str())
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 24
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
            })
            .take(limit.min(3))
        {
            if cancelled() {
                return Ok(vec![]);
            }
            let path = format!("v8/finance/chart/{symbol}?interval=1d&range=1d");
            if let Ok(chart) = yahoo(&path, None)
                && let Some(row) = self.quote(symbol, &chart, target)
            {
                rows.push(row);
            }
        }
        if rows.is_empty() && quotes.iter().any(|q| q["quoteType"] == "EQUITY") {
            return Err("Price or exchange rate unavailable. Try a different listing.".into());
        }
        Ok(rows)
    }

    fn quote(&self, symbol: &str, chart: &Value, target: &Currency) -> Option<CatalogEntry> {
        let meta = &chart["chart"]["result"][0]["meta"];
        if meta["symbol"] != symbol || meta["instrumentType"] != "EQUITY" {
            return None;
        }
        let date = jiff::Timestamp::from_second(meta["regularMarketTime"].as_i64()?)
            .ok()?
            .to_zoned(jiff::tz::TimeZone::UTC)
            .date();
        let mut price =
            Decimal::from_str_exact(&meta["regularMarketPrice"].as_number()?.to_string()).ok()?;
        if price <= Decimal::ZERO {
            return None;
        }
        let code = meta["currency"].as_str()?;
        let source = match code {
            "GBp" | "GBX" => {
                price = price.checked_div(Decimal::ONE_HUNDRED)?;
                lookup("GBP")?
            }
            code if code.bytes().all(|b| b.is_ascii_uppercase()) => lookup(code)?,
            _ => return None,
        };
        let name = meta["shortName"].as_str().unwrap_or(symbol);
        let mut subtitle = format!("{name} · {date}");
        if source.code != target.code {
            subtitle.push_str(&format!(" · {price} {} · ECB {RATE_DATE}", source.code));
        }
        Some(self.row(symbol, subtitle, convert(price, source, target)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::{MockPlatformBackend, OsProfile};

    #[test]
    fn configured_currency_reaches_inline_search_and_copy() {
        let cfg =
            AeroCastConfig::parse_for_profile("[search]\ndefault-currency='JPY'", OsProfile::Macos)
                .unwrap();
        let plugins = default_builtin_plugins(Arc::new(MockPlatformBackend::default()), cfg);
        let get = |id: &str| {
            plugins
                .iter()
                .find(|p| p.manifest().id.as_str() == id)
                .unwrap()
        };
        let answer = get("builtin.calc")
            .inline_query("EUR", SimWallTime(0))
            .unwrap();
        assert_eq!(answer.item.title, "= 173.21 JPY");
        let currencies = get("builtin.currencies");
        let rows = currencies.search("Euro", 5, &|| false).unwrap();
        assert_eq!(rows[0].title, "1 EUR = 173.21 JPY");
        assert!(
            matches!(currencies.execute(&rows[0].stable_key, "copy", &rows[0].payload, None),
            PluginActionOutcome::CopyToClipboard {text, ..} if text == "173.21")
        );
        assert!(
            get("builtin.stocks")
                .search("AAPL", 5, &|| true)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn stock_prices_use_listing_units_and_reject_missing_rates() {
        let stocks = Market::Stocks("EUR".into());
        let quote = |code: &str, price: f64| {
            let data = serde_json::json!({"chart":{"result":[{"meta":{
                "currency":code,"regularMarketPrice":price,"regularMarketTime":1798135201,
                "symbol":"TEST","instrumentType":"EQUITY","shortName":"Example"
            }}]}});
            stocks.quote("TEST", &data, lookup("EUR").unwrap())
        };
        assert_eq!(quote("USD", 106.95).unwrap().title, "TEST = 100 EUR");
        assert_eq!(quote("GBp", 8371.8).unwrap().title, "TEST = 100 EUR");
        assert!(quote("XYZ", 100.0).is_none());
        assert!(quote("USD", 0.0).is_none());
    }
}
