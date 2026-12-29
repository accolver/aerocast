use super::{CalcResult, Decimal, LENGTH, TIME, answer, convert, find, number};

pub(super) fn css(
    input: &str,
    value: Decimal,
    from: &str,
    to: &str,
    font_px: u16,
    context: Option<(Decimal, &str)>,
) -> Option<CalcResult> {
    let mut font = Decimal::from(font_px);
    let mut ppi = Decimal::from(96);
    let relative = matches!(from, "rem" | "em") || matches!(to, "rem" | "em");
    let pixels = |unit: &str| matches!(unit, "px" | "pixel" | "pixels");
    if !relative && !pixels(from) && !pixels(to) {
        return None;
    }
    if let Some((size, unit)) = context {
        if size <= Decimal::ZERO {
            return None;
        }
        match unit {
            "px" | "pixels" | "" if relative => font = size,
            "ppi" | "dpi" if find(LENGTH, from).is_some() || find(LENGTH, to).is_some() => {
                ppi = size
            }
            _ => return None,
        }
    }
    // Use pixels per unit, keeping the inch definition exact.
    let scale = |unit: &str| -> Option<(&'static str, Decimal)> {
        match unit {
            "rem" => Some(("rem", font)),
            "em" => Some(("em", font)),
            "pt" | "point" | "points" => Some(("pt", ppi.checked_div(72.into())?)),
            _ if pixels(unit) => Some(("px", Decimal::ONE)),
            _ => {
                let (symbol, metres) = find(LENGTH, unit)?;
                Some((
                    symbol,
                    metres.checked_mul(ppi)?.checked_div(Decimal::new(254, 4))?,
                ))
            }
        }
    };
    let (_, source) = scale(from)?;
    let (symbol, target) = scale(to)?;
    Some(answer(
        input,
        value.checked_mul(source)?.checked_div(target)?,
        symbol,
    ))
}

pub(super) fn duration(input: &str, seconds: Decimal, to: &str) -> Option<CalcResult> {
    if !matches!(to, "" | "hms" | "hh:mm:ss") {
        let (value, symbol) = convert(seconds, "s", to)?;
        return Some(answer(input, value, symbol));
    }
    let mut result = answer(input, seconds, "s");
    let total = super::rounded_value(seconds);
    let hours = total.checked_div(3600.into())?.trunc();
    let minutes = total
        .checked_rem(3600.into())?
        .checked_div(60.into())?
        .trunc();
    let secs = total.checked_rem(60.into())?.normalize();
    result.formatted = if to.is_empty() {
        if hours > Decimal::ZERO {
            format!("{hours} h {minutes} min {secs} s")
        } else if minutes > Decimal::ZERO {
            format!("{minutes} min {secs} s")
        } else {
            result.formatted
        }
    } else {
        let pad = if secs < Decimal::TEN { "0" } else { "" };
        format!("{hours:02}:{minutes:02}:{pad}{secs}")
    };
    Some(result)
}

// A colon denotes mm:ss (or hh:mm:ss). Return the unconsumed pace suffix.
fn clock(mut total: Decimal, mut rest: &str) -> Option<(Decimal, &str)> {
    if !total.fract().is_zero() || total < Decimal::ZERO {
        return None;
    }
    for _ in 0..2 {
        let Some(tail) = rest.strip_prefix(':') else {
            break;
        };
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        if digits != 2 {
            return None;
        }
        let (part, next) = number(tail)?;
        if part >= Decimal::from(60) || (!part.fract().is_zero() && next.starts_with(':')) {
            return None;
        }
        total = total.checked_mul(60.into())?.checked_add(part)?;
        rest = next;
    }
    Some((total, rest))
}

pub(super) fn mixed(input: &str, value: Decimal, from: &str, to: &str) -> Option<CalcResult> {
    if from.starts_with(':') {
        let (seconds, suffix) = clock(value, from)?;
        if suffix.is_empty() {
            return duration(input, seconds, to);
        }
        return super::rates::clock_pace(input, seconds, suffix, to);
    }
    let mixed = from.replace(", ", " ").replace(" and ", " ");
    let from = mixed.as_str();
    let end = from
        .find(|c: char| c.is_ascii_digit() || c == '.')
        .unwrap_or(from.len());
    let first = from[..end].trim_end();
    let rest = &from[end..];
    let first = if first == "m" && !rest.is_empty() {
        "min"
    } else {
        first
    };
    if let Some((symbol, metres)) = find(LENGTH, first) {
        let mut length = value.checked_mul(metres)?;
        if !rest.is_empty() {
            let (inches, suffix) = number(rest)?;
            let implicit_inches = suffix.is_empty() && matches!(first, "'" | "′" | "’");
            if symbol != "ft" || (!implicit_inches && find(LENGTH, suffix)?.0 != "in") {
                return None;
            }
            let extra = inches.checked_mul(Decimal::new(254, 4))?;
            length = if input.starts_with('-') {
                length.checked_sub(extra)?
            } else {
                length.checked_add(extra)?
            };
        }
        if matches!(
            to,
            "ft in" | "feet inches" | "feet and inches" | "ft and in"
        ) {
            let inches = length.abs().checked_div(Decimal::new(254, 4))?.round_dp(4);
            let feet = inches.checked_div(12.into())?.trunc();
            let remainder = inches.checked_rem(12.into())?.normalize();
            let sign = if length < Decimal::ZERO { "-" } else { "" };
            let mut result = answer(input, length.checked_div(Decimal::new(3048, 4))?, "ft");
            result.formatted = format!("{sign}{feet}′ {remainder}″");
            return Some(result);
        }
        let (amount, target) = convert(length, "m", to)?;
        return Some(answer(input, amount, target));
    }
    // Only a compound duration may use `m` for minutes; standalone `m` is metres.
    let mut factor = find(TIME, first)?.1;
    let mut seconds = value.checked_mul(factor)?;
    let (mut rest, pace) = match rest.find('/').or_else(|| rest.find(" per ")) {
        Some(index) => (rest[..index].trim_end(), Some(rest[index..].trim())),
        None => (rest, None),
    };
    while !rest.is_empty() {
        let (amount, suffix) = number(rest)?;
        let end = suffix
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(suffix.len());
        let unit = suffix[..end].trim_end();
        let next = find(TIME, if unit == "m" { "min" } else { unit })?.1;
        if next >= factor {
            return None;
        }
        factor = next;
        let extra = amount.checked_mul(factor)?;
        seconds = if input.starts_with('-') {
            seconds.checked_sub(extra)?
        } else {
            seconds.checked_add(extra)?
        };
        rest = &suffix[end..];
    }
    if let Some(suffix) = pace {
        return super::rates::clock_pace(input, seconds, suffix, to);
    }
    if seconds < Decimal::ZERO && matches!(to, "hms" | "hh:mm:ss") {
        return None;
    }
    duration(input, seconds, to)
}
