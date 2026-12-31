//! Phrase-based arithmetic. Keep ordinary expressions in builtin.calc.
use super::*;
use cast_calc::CalcResult;
use rust_decimal::Decimal;

mod finance;
mod functions;

const ID: &str = "builtin.math";

pub(super) fn plugin(
    _config: &AeroCastConfig,
    _backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(Math)
}

struct Math;

impl BuiltinPlugin for Math {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            "Natural Language Math",
            "Calculate percentages, bills, interest, fractions and scientific functions offline",
            vec![CommandContribution {
                id: "inline".into(),
                title: "Natural Language Math".into(),
                subtitle: None,
                mode: CommandMode::InlineProvider,
                keywords: ["math", "percent", "tip", "split", "interest", "fraction"]
                    .map(String::from)
                    .into(),
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        )
    }

    fn inline_query(&self, query: &str, now: SimWallTime) -> Option<InlineProviderResult> {
        let result = evaluate(query, now)?;
        let mut answer = inline_answer(ID, result);
        if let Some(percent) = answer.copy_value.strip_suffix('%')
            && let Some(decimal) = number(percent).and_then(|n| n.checked_div(Decimal::ONE_HUNDRED))
        {
            alternate_value(&mut answer, "copy-decimal", "Copy as Decimal", &display(decimal));
        }
        Some(answer)
    }
}

pub(super) fn evaluate(query: &str, now: SimWallTime) -> Option<CalcResult> {
    let query = query.trim();
    if query.is_empty()
        || query.len() > 256
        || query.eq_ignore_ascii_case("e")
        || query
            .bytes()
            .all(|b| b.is_ascii_digit() || b".+-*/^() ".contains(&b))
    {
        return None;
    }
    let mut normalized = query
        .trim_end_matches('?')
        .to_ascii_lowercase()
        .replace('%', " % ")
        .replace('−', "-")
        .replace('×', "*")
        .replace('÷', "/");
    // Only split a sign between two literals in a trailing-percent query.
    // Splitting signs globally would turn negative operands into extra words.
    if let Some(prefix) = normalized.trim_end().strip_suffix('%')
        && let Some((amount, change)) = prefix.rsplit_once(['+', '-'])
        && number(amount.trim()).is_some()
        && number(change.trim()).is_some()
    {
        let sign = &prefix[amount.len()..amount.len() + 1];
        normalized = format!("{amount} {sign} {change} %");
    }
    let words: Vec<_> = normalized
        .split_whitespace()
        .map(|word| match word {
            "percent" | "percentage" => "%",
            other => other,
        })
        .collect();
    let terms = match words.as_slice() {
        ["what", "is" | "are", rest @ ..]
        | ["how", "much", "is", rest @ ..]
        | ["what's" | "calculate" | "compute" | "=", rest @ ..] => rest,
        rest => rest,
    };
    let terms = terms.strip_prefix(&["the"]).unwrap_or(terms);
    let mut answer = percentage(terms)
        .or_else(|| finance::evaluate(terms))
        .or_else(|| fractions(terms))
        .or_else(|| functions::evaluate(terms, now))?;
    // A normalized expression (e.g. uppercase SQRT) may already have an answer.
    if cast_calc::eval(query, now).is_some() {
        return None;
    }
    answer.expression = if answer.expression.is_empty() {
        query.into()
    } else {
        format!("{query} · {}", answer.expression)
    };
    Some(answer)
}

fn answer(category: &str, value: String, detail: String) -> CalcResult {
    CalcResult {
        expression: detail,
        formatted: value.clone(),
        copy_value: value,
        category: category.into(),
    }
}

#[test]
fn percentage_actions_include_decimal_equivalent() {
    let result = Math.inline_query("1 out of 4", SimWallTime(0)).unwrap();
    assert_eq!(result.copy_value, "25%");
    assert_eq!(result.action_values["copy-decimal"], "0.25");
}

fn display(value: Decimal) -> String {
    let rounded = value.round_dp(12);
    if rounded.is_zero() { value } else { rounded }
        .normalize()
        .to_string()
}

fn number(input: &str) -> Option<Decimal> {
    let input = input
        .strip_prefix(['$', '£', '€', '¥', '₹'])
        .unwrap_or(input);
    if input.contains(',') {
        let whole = input.split('.').next()?.trim_start_matches(['+', '-']);
        let mut groups = whole.split(',');
        if !(1..=3).contains(&groups.next()?.len())
            || groups.any(|group| group.len() != 3)
            || input
                .split_once('.')
                .is_some_and(|(_, frac)| frac.contains(','))
        {
            return None;
        }
    }
    if input.contains('_') {
        return None;
    }
    Decimal::from_str_exact(&input.replace(',', "")).ok()
}

fn rate(input: &str) -> Option<Decimal> {
    number(input)?.checked_div(Decimal::ONE_HUNDRED)
}

fn percentage(t: &[&str]) -> Option<CalcResult> {
    let percent = |part: Decimal, base: Decimal| {
        let ratio = part.checked_div(base)?.checked_mul(Decimal::ONE_HUNDRED)?;
        Some(answer(
            "Percentage",
            format!("{}%", display(ratio)),
            String::new(),
        ))
    };
    let mut detail = String::new();
    let value = match t {
        [p, "%", "of" | "on", amount] => number(amount)?.checked_mul(rate(p)?)?,
        [p, "%", "off", amount]
        | [amount, "minus" | "-", p, "%"]
        | [p, "%", "discount", "on", amount]
        | ["subtract", p, "%", "from", amount]
        | [p, "%", "less", "than", amount]
        | [amount, "decreased", "by", p, "%"]
        | ["decrease" | "reduce" | "discount", amount, "by", p, "%"]
        | [amount, "less", p, "%"]
        | [amount, "with", p, "%", "off"] => {
            let base = number(amount)?;
            let saving = base.checked_mul(rate(p)?)?;
            detail = format!("Discount {}", display(saving));
            base.checked_sub(saving)?
        }
        [amount, "plus" | "+", p, "%"]
        | ["increase" | "raise", amount, "by", p, "%"]
        | [amount, "increased", "by", p, "%"]
        | [p, "%", "increase", "on", amount]
        | ["add", p, "%", "to", amount]
        | [p, "%", "more", "than", amount] => {
            number(amount)?.checked_mul(Decimal::ONE.checked_add(rate(p)?)?)?
        }
        [part, "is", p, "%", "of", "what"] => number(part)?.checked_div(rate(p)?)?,
        [a, "is", "what", "%", "of", b]
        | ["what", "%", "of", b, "is", a]
        | ["what", "%", "is", a, "of", b]
        | [a, "as", "a", "%", "of", b]
        | [a, "out", "of", b]
        | [a, "out", "of", b, "as", "a", "%"]
        | ["what", "%", "is", a, "out", "of", b] => return percent(number(a)?, number(b)?),
        ["%", "change" | "increase" | "decrease", "from", a, "to", b]
        | ["relative", "change", "from", a, "to", b]
        | ["from", a, "to", b, "%", "change"]
        | ["%", "change" | "increase" | "decrease", a, "to", b]
        | [a, "to", b, "%", "change"]
        | ["%", "change", "between", a, "and", b]
        | ["%", "from", a, "to", b] => {
            let base = number(a)?;
            return percent(number(b)?.checked_sub(base)?, base.abs());
        }
        ["%", "difference", "between", a, "and", b]
        | ["%", "between", a, "and", b]
        | ["%", "difference", a, "and", b] => {
            let (a, b) = (number(a)?, number(b)?);
            let mean = a.abs().checked_add(b.abs())?.checked_div(Decimal::TWO)?;
            return percent(a.checked_sub(b)?.abs(), mean);
        }
        [a, "as" | "to", "%"] | [a, "as", "a", "%"] => return percent(ratio(a)?, Decimal::ONE),
        [a, "%", "of", b, "is", "what"] => number(b)?.checked_mul(rate(a)?)?,
        [p, "%", "as" | "to", "decimal"] | [p, "%", "as", "a", "decimal"] => rate(p)?,
        _ => return None,
    };
    Some(answer("Percentage", display(value), detail))
}

fn ratio(input: &str) -> Option<Decimal> {
    match input.split_once('/') {
        Some((n, d)) => number(n)?.checked_div(number(d)?),
        None => number(input),
    }
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn fractions(t: &[&str]) -> Option<CalcResult> {
    let (input, percent) = match t {
        [x, "to" | "as", "decimal"] | [x, "as", "a", "decimal"] => {
            return Some(answer("Decimal", display(ratio(x)?), String::new()));
        }
        ["simplify" | "reduce", x] | [x, "as" | "to", "fraction"] | [x, "as", "a", "fraction"] => {
            (*x, false)
        }
        [x, "%", "as" | "to", "fraction"] | [x, "%", "as", "a", "fraction"] => (*x, true),
        ["half", "of", x] | ["a", "half", "of", x] => {
            let value = number(x)?.checked_div(Decimal::TWO)?;
            return Some(answer("Fraction", display(value), String::new()));
        }
        ["quarter", "of", x] | ["a", "quarter", "of", x] => {
            let value = number(x)?.checked_div(Decimal::from(4))?;
            return Some(answer("Fraction", display(value), String::new()));
        }
        [x, "of", y] if x.contains('/') => {
            let value = ratio(x)?.checked_mul(number(y)?)?;
            return Some(answer("Fraction", display(value), String::new()));
        }
        _ => return None,
    };
    // Reduce exact mantissas, avoiding a decimal approximation of e.g. 1/3.
    let (n, d) = input.split_once('/').unwrap_or((input, "1"));
    let (n, d) = (number(n)?.normalize(), number(d)?.normalize());
    if d.is_zero() {
        return None;
    }
    let mut top = n
        .mantissa()
        .checked_mul(10_i128.pow(d.scale()))?
        .checked_mul(d.mantissa().signum())?;
    let mut bottom = d.mantissa().abs().checked_mul(10_i128.pow(n.scale()))?;
    if percent {
        bottom = bottom.checked_mul(100)?;
    }
    let divisor = gcd(top.checked_abs()?, bottom);
    top /= divisor;
    bottom /= divisor;
    let value = if bottom == 1 {
        top.to_string()
    } else {
        format!("{top}/{bottom}")
    };
    Some(answer("Fraction", value, String::new()))
}

#[cfg(test)]
mod tests;
