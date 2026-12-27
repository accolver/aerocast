//! ECB reference rates per EUR from https://api.frankfurter.dev/v1/2026-12-24.
use super::*;

pub const RATE_DATE: &str = "2026-12-24";

pub struct Currency {
    pub code: &'static str,
    pub name: &'static str,
    rate: Decimal,
}

const fn currency(code: &'static str, name: &'static str, units: u32, scale: u32) -> Currency {
    Currency {
        code,
        name,
        rate: Decimal::from_parts(units, 0, 0, false, scale),
    }
}

pub const ALL: &[Currency] = &[
    currency("AUD", "Australian Dollar", 16412, 4),
    currency("BRL", "Brazilian Real", 60418, 4),
    currency("CAD", "Canadian Dollar", 15362, 4),
    currency("CHF", "Swiss Franc", 9249, 4),
    currency("CNY", "Chinese Yuan", 71433, 4),
    currency("CZK", "Czech Koruna", 24493, 3),
    currency("DKK", "Danish Krone", 74748, 4),
    currency("EUR", "Euro", 1, 0),
    currency("GBP", "British Pound", 83718, 5),
    currency("HKD", "Hong Kong Dollar", 83825, 4),
    currency("HUF", "Hungarian Forint", 36558, 2),
    currency("IDR", "Indonesian Rupiah", 1970966, 2),
    currency("ILS", "Israeli New Shekel", 35323, 4),
    currency("INR", "Indian Rupee", 993505, 4),
    currency("ISK", "Icelandic Króna", 1358, 1),
    currency("JPY", "Japanese Yen", 17321, 2),
    currency("KRW", "South Korean Won", 142752, 2),
    currency("MXN", "Mexican Peso", 21322, 3),
    currency("MYR", "Malaysian Ringgit", 44481, 4),
    currency("NOK", "Norwegian Krone", 10664, 3),
    currency("NZD", "New Zealand Dollar", 19855, 4),
    currency("PHP", "Philippine Peso", 6856, 2),
    currency("PLN", "Polish Złoty", 44243, 4),
    currency("RON", "Romanian Leu", 53489, 4),
    currency("SEK", "Swedish Krona", 11238, 3),
    currency("SGD", "Singapore Dollar", 13894, 4),
    currency("THB", "Thai Baht", 36267, 3),
    currency("TRY", "Turkish Lira", 551905, 4),
    currency("USD", "US Dollar", 10695, 4),
    currency("ZAR", "South African Rand", 189841, 4),
];

pub fn lookup(code: &str) -> Option<&'static Currency> {
    ALL.iter().find(|c| c.code.eq_ignore_ascii_case(code))
}

pub fn convert(amount: Decimal, from: &Currency, to: &Currency) -> Option<String> {
    let value = if from.code == to.code {
        amount
    } else {
        amount.checked_mul(to.rate)?.checked_div(from.rate)?
    };
    // Keep small exchange rates visible, including one rupiah in pounds.
    let rounded = value.round_dp(8);
    Some(
        if rounded.is_zero() { value } else { rounded }
            .normalize()
            .to_string(),
    )
}

pub(super) fn eval(input: &str, default: &str) -> Option<CalcResult> {
    let tokens: Vec<_> = input.split_whitespace().collect();
    let (source, target) = match tokens.as_slice() {
        [source @ .., op, code]
            if op.eq_ignore_ascii_case("to") || op.eq_ignore_ascii_case("in") =>
        {
            (source, lookup(code)?)
        }
        source => (source, lookup(default)?),
    };
    let (amount, from) = match source {
        [code] => (Decimal::ONE, lookup(code)?),
        [amount, code] => (Decimal::from_str_exact(amount).ok()?, lookup(code)?),
        _ => return None,
    };
    let value = convert(amount, from, target)?;
    Some(CalcResult {
        expression: format!("{amount} {} · ECB {RATE_DATE}", from.code),
        formatted: format!("{value} {}", target.code),
        copy_value: value,
        category: "Currency".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_overrides_and_cross_rates() {
        assert_eq!(
            crate::eval("eur", SimWallTime(0)).unwrap().formatted,
            "1.0695 USD"
        );
        assert_eq!(eval("2.5 EUR", "JPY").unwrap().formatted, "433.025 JPY");
        assert_eq!(
            eval("106.95 usd TO gbp", "JPY").unwrap().formatted,
            "83.718 GBP"
        );
        assert_ne!(eval("IDR", "GBP").unwrap().copy_value, "0");
        assert!(eval("79228162514264337593543950335 EUR", "JPY").is_none());
        assert!(eval("1 XYZ", "USD").is_none());
        assert!(eval("1 EUR to", "USD").is_none());
    }
}
