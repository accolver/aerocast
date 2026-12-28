use super::*;
use rust_decimal::RoundingStrategy;

fn money(value: Decimal) -> String {
    value
        .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
        .normalize()
        .to_string()
}

pub(super) fn evaluate(terms: &[&str]) -> Option<CalcResult> {
    match terms {
        ["simple", "interest", rest @ ..] | ["interest", rest @ ..] => interest(rest, false),
        ["compound", "interest", rest @ ..] | ["compound", rest @ ..] => interest(rest, true),
        _ => bill(terms),
    }
}

fn interest(terms: &[&str], compound: bool) -> Option<CalcResult> {
    let terms = terms.strip_prefix(&["on"]).unwrap_or(terms);
    let [
        principal,
        "at" | "@",
        p,
        "%",
        "for" | "over",
        duration,
        unit,
        rest @ ..,
    ] = terms
    else {
        return None;
    };
    let principal = number(principal)?;
    let annual = rate(p)?;
    let years = match *unit {
        "year" | "years" | "yr" | "yrs" => number(duration)?,
        "month" | "months" => number(duration)?.checked_div(Decimal::from(12))?,
        _ => return None,
    };
    if principal < Decimal::ZERO || years <= Decimal::ZERO {
        return None;
    }
    let gain = if compound {
        let frequency = match rest {
            [] | ["annually" | "yearly"] | ["compounded", "annually" | "yearly"] => 1,
            ["quarterly"] | ["compounded", "quarterly"] => 4,
            ["monthly"] | ["compounded", "monthly"] => 12,
            ["daily"] | ["compounded", "daily"] => 365,
            _ => return None,
        };
        let periods = years.checked_mul(Decimal::from(frequency))?.round_dp(12);
        if !periods.fract().is_zero() || periods > Decimal::from(1_000_000) || periods.is_zero() {
            return None;
        }
        let mut count = u32::try_from(periods).ok()?;
        let mut factor = Decimal::ONE.checked_add(annual.checked_div(Decimal::from(frequency))?)?;
        if factor < Decimal::ZERO {
            return None;
        }
        let mut balance = principal;
        while count > 0 {
            if count & 1 == 1 {
                balance = balance.checked_mul(factor)?;
            }
            count >>= 1;
            if count > 0 {
                factor = factor.checked_mul(factor)?;
            }
        }
        balance.checked_sub(principal)?
    } else {
        if !rest.is_empty() {
            return None;
        }
        principal.checked_mul(annual)?.checked_mul(years)?
    };
    let balance = money(principal.checked_add(gain)?);
    let gain = money(gain);
    Some(if compound {
        answer("Compound interest", balance, format!("Interest {gain}"))
    } else {
        answer("Simple interest", gain, format!("Balance {balance}"))
    })
}

fn bill(terms: &[&str]) -> Option<CalcResult> {
    let terms = terms
        .strip_suffix(&["people"])
        .or_else(|| terms.strip_suffix(&["ways"]))
        .unwrap_or(terms);
    let (terms, people) = match terms {
        [
            "split",
            amount,
            "among" | "between" | "by" | "for" | "with",
            n,
            rest @ ..,
        ] if n.parse::<u32>().is_ok() => {
            let mut body = vec![*amount];
            body.extend_from_slice(rest.strip_prefix(&["people"]).unwrap_or(rest));
            return charges(&body, Some(n));
        }
        [
            body @ ..,
            "split",
            "among" | "between" | "by" | "for" | "with",
            n,
        ]
        | [body @ .., "split", n] => (body, Some(*n)),
        ["split", body @ .., "among" | "between" | "by" | "for", n] => (body, Some(*n)),
        _ => (terms, None),
    };
    charges(terms, people)
}

fn charges(terms: &[&str], people: Option<&str>) -> Option<CalcResult> {
    // A percentage followed by "tip on" asks for the full bill. Put the tip
    // in the subtitle, and accept "tip 15% on 80" for just the gratuity.
    let (amount, extras) = match terms {
        [p, "%", "tip", "on", amount] => return charges(&[amount, "with", p, "%", "tip"], people),
        [kind @ ("tip" | "tax"), p, "%", "on" | "of", amount]
        | [p, "%", kind @ ("tip" | "tax"), "on" | "of", amount]
        | [kind @ ("tip" | "tax"), amount, "at", p, "%"]
        | [kind @ ("tip" | "tax"), "on", amount, "at", p, "%"]
        | [kind @ ("tip" | "tax"), amount, p, "%"] => {
            let base = number(amount)?;
            let charge = base.checked_mul(rate(p)?)?;
            if base < Decimal::ZERO || charge < Decimal::ZERO {
                return None;
            }
            if people.is_some() {
                return charges(&[amount, "with", p, "%", kind], people);
            }
            let category = if *kind == "tip" { "Tip" } else { "Tax" };
            return Some(answer(
                category,
                money(charge),
                format!("Total {}", money(base.checked_add(charge)?)),
            ));
        }
        [amount, rest @ ..] => (*amount, rest),
        _ => return None,
    };
    let base = number(amount)?;
    if base < Decimal::ZERO {
        return None;
    }
    let mut tip = None;
    let mut tax = None;
    let mut extras = extras;
    while !extras.is_empty() {
        let [
            op @ ("with" | "plus" | "+" | "and"),
            p,
            "%",
            kind,
            rest @ ..,
        ] = extras
        else {
            return None;
        };
        if *op == "and" && tip.is_none() && tax.is_none() {
            return None;
        }
        extras = rest;
        let charge = base.checked_mul(rate(p)?)?;
        if charge < Decimal::ZERO {
            return None;
        }
        match *kind {
            "tip" if tip.is_none() => tip = Some(charge),
            "tax" if tax.is_none() => tax = Some(charge),
            _ => return None,
        }
    }
    let total = base
        .checked_add(tip.unwrap_or_default())?
        .checked_add(tax.unwrap_or_default())?;
    let mut details = Vec::new();
    if let Some(tip) = tip {
        details.push(format!("Tip {}", money(tip)));
    }
    if let Some(tax) = tax {
        details.push(format!("Tax {}", money(tax)));
    }
    let (category, value) = if let Some(n) = people {
        let count = n.parse::<u32>().ok()?;
        details.push(format!("Total {}", money(total)));
        ("Per person", total.checked_div(Decimal::from(count))?)
    } else if !details.is_empty() {
        ("Total", total)
    } else {
        return None;
    };
    Some(answer(category, money(value), details.join(" · ")))
}
