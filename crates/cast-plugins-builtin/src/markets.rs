//! Search views keep stock queries out of ordinary launcher searches.
use super::*;
use cast_calc::currency::{Currency, Table, convert};
use rust_decimal::Decimal;
use serde_json::Value;

mod http;
mod rates;
pub use rates::Rates;

pub(super) fn rates(config: &AeroCastConfig) -> Rates {
    Rates::configured(config)
}

pub(super) fn plugins_with_rates(
    config: &AeroCastConfig,
    rates: Rates,
) -> Vec<Box<dyn BuiltinPlugin>> {
    let numbers = numbers::Numbers::from_config(config);
    let code = &config.search.default_currency;
    vec![
        Box::new(CalcPlugin(code.clone(), rates.clone())),
        Box::new(Market::Currencies(code.clone(), rates.clone(), numbers)),
        Box::new(Market::Stocks(code.clone(), rates, numbers)),
    ]
}

fn valid_symbol(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.len() <= 24
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
}

enum Market {
    Currencies(String, Rates, numbers::Numbers),
    Stocks(String, Rates, numbers::Numbers),
}

fn coin(query: &str) -> Option<&'static str> {
    const COINS: &[(&str, &str)] = &[
        ("BTC", "Bitcoin"),
        ("ETH", "Ethereum"),
        ("SOL", "Solana"),
        ("XRP", "Ripple"),
        ("DOGE", "Dogecoin"),
        ("ADA", "Cardano"),
        ("LTC", "Litecoin"),
        ("BNB", "Binance Coin"),
        ("USDT", "Tether"),
        ("USDC", "USD Coin"),
    ];
    COINS
        .iter()
        .find(|(symbol, name)| {
            symbol.eq_ignore_ascii_case(query) || name.eq_ignore_ascii_case(query)
        })
        .map(|(symbol, _)| *symbol)
}

fn action(id: &str, title: &str) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: match id {
            "search" | "copy" => Some("Enter".into()),
            "paste" => Some("Mod+Enter".into()),
            _ => None,
        },
        destructive: false,
        section: None,
    }
}

impl Market {
    fn details(&self) -> (&'static str, &'static str, &'static str, &str) {
        match self {
            Self::Currencies(code, rates, _) => (
                "builtin.currencies",
                "Search Currencies",
                if rates.enabled() {
                    "Currency name, code or type refresh"
                } else {
                    "Currency name or code"
                },
                code,
            ),
            Self::Stocks(code, ..) => (
                "builtin.stocks",
                "Search Stocks",
                "Company, ticker or crypto on Yahoo Finance",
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
                Self::Currencies(..) => vec!["currency".into(), "exchange rates".into()],
                Self::Stocks(..) => vec![
                    "shares".into(),
                    "ticker".into(),
                    "crypto".into(),
                    "bitcoin".into(),
                ],
            },
            category: "Command".into(),
            priority: 10,
            icon: IconSpec::Symbol(
                match self {
                    Self::Currencies(..) => "coins",
                    Self::Stocks(..) => "trending-up",
                }
                .into(),
            ),
            actions: vec![action("search", title)],
            payload: BTreeMap::new(),
        }
    }

    fn row(&self, symbol: &str, subtitle: String, value: String, currency: &str) -> CatalogEntry {
        let (Self::Currencies(_, _, numbers) | Self::Stocks(_, _, numbers)) = self;
        let formatted = format!("{} {currency}", numbers.display(&value));
        let title = format!("{symbol} = {formatted}");
        let code = symbol.strip_prefix("1 ").unwrap_or(symbol);
        CatalogEntry {
            title: title.clone(),
            subtitle: Some(subtitle),
            actions: vec![
                action("copy", "Copy Value"),
                action("paste", "Paste Value"),
                action("formatted", "Copy Value with Currency"),
                action("quote", "Copy Full Quote"),
                action("symbol", "Copy Symbol"),
            ],
            payload: BTreeMap::from([
                ("value".into(), value),
                ("formatted".into(), formatted),
                ("quote".into(), title),
                ("symbol".into(), code.into()),
            ]),
            ..self.command()
        }
    }
}

impl BuiltinPlugin for Market {
    fn manifest(&self) -> PluginManifest {
        let (id, title, hint, _) = self.details();
        let mut manifest = builtin_manifest(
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
        );
        let caps = &mut manifest.capabilities;
        caps.clipboard_write = true;
        let (Self::Currencies(_, rates, _) | Self::Stocks(_, rates, _)) = self;
        if rates.enabled() {
            caps.network_domains.push("api.frankfurter.dev".into());
        }
        if matches!(self, Self::Stocks(..)) {
            caps.network_domains.push("query1.finance.yahoo.com".into());
        }
        if !caps.network_domains.is_empty() {
            caps.exec_binaries.push("curl".into());
        }
        manifest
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
        let (Self::Currencies(_, rates, _) | Self::Stocks(_, rates, _)) = self;
        let manual = matches!(self, Self::Currencies(..)) && query.eq_ignore_ascii_case("refresh");
        let update = rates.refresh(manual, cancelled);
        if cancelled() {
            return Ok(vec![]);
        }
        if manual {
            update?;
        }
        let table = rates.table();
        let target = table
            .lookup(self.details().3)
            .ok_or("Unsupported default currency")?;
        match self {
            Self::Currencies(..) => {
                let q = query.to_lowercase();
                Ok(table
                    .currencies()
                    .iter()
                    .filter(|c| {
                        manual
                            || c.code.to_lowercase().contains(&q)
                            || c.name.to_lowercase().contains(&q)
                    })
                    .take(limit)
                    .filter_map(|c| {
                        Some(self.row(
                            &format!("1 {}", c.code),
                            format!("{} · ECB {}", c.name, table.date()),
                            convert(Decimal::ONE, c, target)?,
                            target.code,
                        ))
                    })
                    .collect())
            }
            Self::Stocks(..) => self.stocks(query, &table, target, limit, cancelled),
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
        let field = match action {
            "copy" | "paste" => "value",
            "formatted" | "quote" | "symbol" => action,
            _ => return PluginActionOutcome::Error("Unknown market action".into()),
        };
        if key == &self.command().stable_key && let Some(value) = payload.get(field)
        {
            if action == "paste" {
                return PluginActionOutcome::PasteToOrigin {
                    text: value.clone(),
                    hud: None,
                    hide_overlay: true,
                };
            }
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
fn yahoo(path: &str, query: Option<&str>, cancelled: &dyn Fn() -> bool) -> Result<Value, String> {
    http::get(
        &format!("https://query1.finance.yahoo.com/{path}"),
        query,
        cancelled,
    )
}

impl Market {
    fn stocks(
        &self,
        query: &str,
        table: &Table,
        target: &Currency,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        let mut rows = vec![];
        let upper = query.to_ascii_uppercase();
        let crypto = coin(upper.strip_suffix("-USD").unwrap_or(&upper));
        if let Some(code) = crypto {
            let symbol = format!("{code}-USD");
            let path = format!("v8/finance/chart/{symbol}?interval=1d&range=1d");
            if let Ok(chart) = yahoo(&path, None, cancelled)
                && !cancelled()
                && let Some(row) = self.quote(&symbol, &chart, table, target)
            {
                rows.push(row);
            } else if !cancelled()
                && let Self::Stocks(_, rates, _) = self
                && let Some(answer) = rates.eval(code, SimWallTime(0), target.code)
            {
                rows.push(self.row(
                    &symbol,
                    format!("Cached · {}", answer.expression),
                    answer.copy_value,
                    target.code,
                ));
            }
            if rows.len() == limit || upper.ends_with("-USD") {
                return if rows.is_empty() {
                    Err("Crypto price unavailable".into())
                } else {
                    Ok(rows)
                };
            }
        }
        let results = match yahoo(
            "v1/finance/search?quotesCount=10&newsCount=0",
            Some(query),
            cancelled,
        ) {
            Err(_) if !rows.is_empty() => return Ok(rows),
            other => other?,
        };
        let quotes = results["quotes"]
            .as_array()
            .ok_or("Invalid stock search response")?;
        for symbol in quotes
            .iter()
            .filter(|q| q["quoteType"] == "EQUITY")
            .filter_map(|q| q["symbol"].as_str())
            .filter(|s| valid_symbol(s))
            .take(limit.min(3) - rows.len())
        {
            if cancelled() {
                return Ok(vec![]);
            }
            let path = format!("v8/finance/chart/{symbol}?interval=1d&range=1d");
            if let Ok(chart) = yahoo(&path, None, cancelled)
                && let Some(row) = self.quote(symbol, &chart, table, target)
            {
                rows.push(row);
            }
        }
        if rows.is_empty()
            && (crypto.is_some() || quotes.iter().any(|q| q["quoteType"] == "EQUITY"))
        {
            return Err("Price or exchange rate unavailable. Try a different listing.".into());
        }
        Ok(rows)
    }

    fn quote(
        &self,
        symbol: &str,
        chart: &Value,
        table: &Table,
        target: &Currency,
    ) -> Option<CatalogEntry> {
        let meta = &chart["chart"]["result"][0]["meta"];
        let crypto = symbol.strip_suffix("-USD").and_then(coin);
        let kind = if crypto.is_some() {
            "CRYPTOCURRENCY"
        } else {
            "EQUITY"
        };
        if meta["symbol"] != symbol || meta["instrumentType"] != kind {
            return None;
        }
        let timestamp: i64 = meta["regularMarketTime"].as_str()?.parse().ok()?;
        if timestamp <= 0 || timestamp > jiff::Timestamp::now().as_second().saturating_add(300) {
            return None;
        }
        let date = jiff::Timestamp::from_second(timestamp)
            .ok()?
            .to_zoned(jiff::tz::TimeZone::UTC)
            .date();
        let mut price = http::decimal(&meta["regularMarketPrice"])?;
        let code = meta["currency"].as_str()?;
        if let Some(symbol) = crypto {
            if code != "USD" {
                return None;
            }
            if let Self::Stocks(_, rates, _) = self {
                rates.remember(symbol, price, timestamp);
            }
        }
        let source = match code {
            "GBp" | "GBX" => {
                price = price.checked_div(Decimal::ONE_HUNDRED)?;
                table.lookup("GBP")?
            }
            code if code.bytes().all(|b| b.is_ascii_uppercase()) => table.lookup(code)?,
            _ => return None,
        };
        let name = meta["shortName"].as_str().unwrap_or(symbol);
        let mut subtitle = format!("{name} · {date}");
        if source.code != target.code {
            subtitle.push_str(&format!(
                " · {price} {} · ECB {}",
                source.code,
                table.date()
            ));
        }
        Some(self.row(
            symbol,
            subtitle,
            convert(price, source, target)?,
            target.code,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::{MockPlatformBackend, OsProfile};

    #[test]
    fn custom_font_base_preserves_explicit_context_and_copy_value() {
        let config = AeroCastConfig::parse_for_profile(
            "[plugins.'builtin.calc'.preferences]\nrem-base='20'\nsyntax-color='#F59E0B'",
            OsProfile::Macos,
        )
        .unwrap();
        let plugin = CalcPlugin("USD".into(), rates(&config));
        for (query, title) in [
            ("1.5rem in px", "= 30 px"),
            ("40px to em", "= 2 em"),
            ("40px to em at 10px", "= 4 em"),
            ("96px in inches", "= 1 in"),
        ] {
            let mut answer = plugin.inline_query(query, SimWallTime(0)).unwrap();
            let copy = answer.copy_value.clone();
            style_calculation(&config, &mut answer);
            assert_eq!(answer.item.title, title);
            assert_eq!(answer.copy_value, copy);
            assert!(
                matches!(answer.item.icon, IconSpec::Badge { accent, .. } if accent == "#F59E0B")
            );
        }
    }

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
        assert!(
            currencies
                .manifest()
                .capabilities
                .network_domains
                .is_empty()
        );
        assert!(
            get("builtin.stocks")
                .manifest()
                .capabilities
                .network_domains
                .contains(&"query1.finance.yahoo.com".into())
        );
        let rows = currencies.search("Euro", 5, &|| false).unwrap();
        assert_eq!(rows[0].title, "1 EUR = 173.21 JPY");
        for (action, expected) in [("symbol", "EUR"), ("formatted", "173.21 JPY"), ("quote", "1 EUR = 173.21 JPY")] {
            assert!(matches!(
                currencies.execute(&rows[0].stable_key, action, &rows[0].payload, None),
                PluginActionOutcome::CopyToClipboard { text, .. } if text == expected
            ));
        }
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
    fn crypto_quote_is_available_offline_and_checks_listing() {
        let rates = Rates::default();
        let stocks = Market::Stocks("EUR".into(), rates.clone(), Default::default());
        let table = rates.table();
        let target = table.lookup("EUR").unwrap();
        let mut chart = serde_json::json!({"chart":{"result":[{"meta":{
            "currency":"USD","regularMarketPrice":"10695","regularMarketTime":"1700000000",
            "symbol":"BTC-USD","instrumentType":"EQUITY"
        }}]}});
        assert!(stocks.quote("BTC-USD", &chart, &table, target).is_none());
        assert!(rates.eval("BTC", SimWallTime(0), "USD").is_none());
        chart["chart"]["result"][0]["meta"]["instrumentType"] = "CRYPTOCURRENCY".into();
        assert_eq!(
            stocks
                .quote("BTC-USD", &chart, &table, target)
                .unwrap()
                .title,
            "BTC-USD = 10000 EUR"
        );
        let answer = rates
            .eval("0.001 btc to EUR", SimWallTime(0), "USD")
            .unwrap();
        assert_eq!(answer.formatted, "10 EUR");
        assert!(answer.expression.contains("Yahoo"));
        assert_eq!(
            rates
                .eval("Bitcoin", SimWallTime(0), "USD")
                .unwrap()
                .copy_value,
            "10695"
        );
        assert_eq!(
            rates
                .eval("0.1+0.2", SimWallTime(0), "USD")
                .unwrap()
                .copy_value,
            "0.3"
        );
    }

    #[test]
    fn stock_prices_use_listing_units_and_reject_missing_rates() {
        let stocks = Market::Stocks("EUR".into(), Rates::default(), Default::default());
        let table = Table::default();
        let quote = |code: &str, price: &str| {
            let data = serde_json::json!({"chart":{"result":[{"meta":{
                "currency":code,"regularMarketPrice":price,"regularMarketTime":"1700000000",
                "symbol":"TEST","instrumentType":"EQUITY","shortName":"Example"
            }}]}});
            stocks.quote("TEST", &data, &table, table.lookup("EUR").unwrap())
        };
        assert_eq!(quote("USD", "106.95").unwrap().title, "TEST = 100 EUR");
        assert_eq!(quote("GBp", "8371.8").unwrap().title, "TEST = 100 EUR");
        assert!(quote("XYZ", "100").is_none());
        assert!(quote("USD", "0").is_none());
    }

    #[test]
    fn symbol_validation_clock_skew_and_normalized_currency() {
        for bad in ["", ".", "..", "-a", ".a", "A/B"] {
            assert!(!valid_symbol(bad), "{bad}");
        }
        assert!(!valid_symbol(&"A".repeat(25)));
        for good in ["AAPL", "BRK-B", "BRK.B", "0700.HK"] {
            assert!(valid_symbol(good), "{good}");
        }

        let stocks = Market::Stocks("eur".into(), Rates::default(), Default::default());
        let table = Table::default();
        let target = table.lookup("eur").unwrap();
        let now = jiff::Timestamp::now().as_second();
        let quote_at = |ts: i64| {
            let data = serde_json::json!({"chart":{"result":[{"meta":{
                "currency":"USD","regularMarketPrice":"106.95","regularMarketTime":ts.to_string(),
                "symbol":"TEST","instrumentType":"EQUITY","shortName":"Example"
            }}]}});
            stocks.quote("TEST", &data, &table, target)
        };
        assert_eq!(quote_at(now + 120).unwrap().title, "TEST = 100 EUR");
        assert!(quote_at(now + 600).is_none());
    }
}
