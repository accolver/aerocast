use super::*;
use rust_decimal::prelude::{FromPrimitive, ToPrimitive};

pub(super) fn evaluate(t: &[&str], now: SimWallTime) -> Option<CalcResult> {
    if t.contains(&"%") {
        return None;
    }
    let expression = match t {
        ["add", a, "and" | "to", b] => format!("({a})+({b})"),
        ["subtract", a, "from", b] => format!("({b})-({a})"),
        ["multiply", a, "by", b] => format!("({a})*({b})"),
        ["divide", a, "by", b] => format!("({a})/({b})"),
        ["square", "root", "of", rest @ ..] => format!("sqrt({})", rest.join(" ")),
        ["cube", "root", "of", rest @ ..] => format!("cbrt({})", rest.join(" ")),
        ["absolute", "value", "of", x] => format!("abs({x})"),
        [x, "to", "the", "power", "of", y] | [x, "raised", "to", y] => format!("({x})^({y})"),
        [
            name @ ("sum" | "average" | "mean" | "median" | "min" | "max" | "gcd" | "lcm"),
            "of",
            values @ ..,
        ] => {
            let args: Vec<String> = values
                .iter()
                .filter(|s| **s != "and")
                .map(|s| {
                    let item = s.trim_end_matches(',');
                    super::number(item)
                        .map(|n| n.normalize().to_string())
                        .unwrap_or_else(|| item.to_string())
                })
                .collect();
            format!("{name}({})", args.join(","))
        }
        [name, "of", value] | [name, value] if is_function(name) => format!("{name}({value})"),
        [name @ ("sin" | "cos" | "tan"), value, "degrees" | "deg"] => format!("{name}({value}°)"),
        [value] if value.ends_with('!') => {
            let operand = value.strip_suffix('!')?;
            operand.parse::<u32>().ok()?;
            format!("factorial({operand})")
        }
        _ => t
            .iter()
            .map(|s| match *s {
                "plus" => "+",
                "minus" => "-",
                "times" | "x" => "*",
                "over" => "/",
                "mod" | "modulo" => "%",
                "squared" => "^2",
                "cubed" => "^3",
                _ => *s,
            })
            .collect::<Vec<_>>()
            .join(" ")
            .replace("divided by", "/")
            .replace("multiplied by", "*"),
    };
    let value = expression_value(&expression.replace('π', "pi"), now, 0)?;
    Some(answer("Calculator", display(value), String::new()))
}

fn is_function(name: &str) -> bool {
    matches!(
        name,
        "abs"
            | "round"
            | "sqrt"
            | "cbrt"
            | "floor"
            | "ceil"
            | "factorial"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "ln"
            | "log"
            | "log10"
            | "log2"
            | "exp"
            | "degrees"
            | "radians"
    )
}

// Evaluate nested calls from the inside out. Delegate arithmetic and precedence
// to the decimal calculator, never feeding it arbitrary conversion queries.
fn expression_value(input: &str, now: SimWallTime, depth: usize) -> Option<Decimal> {
    if depth > 12 {
        return None;
    }
    let input = input.trim();
    let mut expression = String::new();
    let mut chars = input.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if !c.is_ascii_alphabetic() {
            if !c.is_ascii_digit() && !".+-*/^%() ".contains(c) {
                return None;
            }
            expression.push(c);
            continue;
        }
        while chars
            .next_if(|(_, ch)| ch.is_ascii_alphanumeric())
            .is_some()
        {}
        let end = chars.peek().map_or(input.len(), |(i, _)| *i);
        let name = &input[start..end];
        if matches!(name, "pi" | "e") {
            expression.push_str(name);
            continue;
        }
        let (open, '(') = chars.next()? else {
            return None;
        };
        let mut arg_start = open + 1;
        let mut nested = 0;
        let mut args = Vec::new();
        loop {
            let (i, ch) = chars.next()?;
            match ch {
                ',' | ')' if nested == 0 => {
                    let arg = input[arg_start..i].trim();
                    let value = if let Some(degrees) = arg.strip_suffix('°') {
                        if !matches!(name, "sin" | "cos" | "tan") {
                            return None;
                        }
                        let deg = expression_value(degrees, now, depth + 1)?
                            .checked_rem(Decimal::from(360))?;
                        Decimal::from_f64(deg.to_f64()?.to_radians())?
                    } else {
                        expression_value(arg, now, depth + 1)?
                    };
                    args.push(value);
                    if ch == ')' {
                        break;
                    }
                    arg_start = i + 1;
                }
                '(' => nested += 1,
                ')' => nested -= 1,
                _ => {}
            }
        }
        let value = apply(name, &mut args)?;
        expression.push_str(&format!("({value})"));
    }
    if let Ok(value) = Decimal::from_str_exact(&expression) {
        return Some(value);
    }
    if matches!(expression.as_str(), "pi" | "e") {
        expression = format!("({expression})");
    }
    let result = cast_calc::eval(&expression, now)?;
    (result.category == "Calculator").then_some(())?;
    Decimal::from_str_exact(&result.copy_value).ok()
}

fn apply(name: &str, args: &mut [Decimal]) -> Option<Decimal> {
    let x = *args.first()?;
    let n = Decimal::from(args.len());
    match name {
        "sum" | "mean" | "average" => {
            let sum = args
                .iter()
                .try_fold(Decimal::ZERO, |sum, &y| sum.checked_add(y))?;
            if name == "sum" {
                Some(sum)
            } else {
                sum.checked_div(n)
            }
        }
        "median" => {
            args.sort_unstable();
            let mid = args.len() / 2;
            if args.len().is_multiple_of(2) {
                args[mid - 1]
                    .checked_add(args[mid])?
                    .checked_div(Decimal::TWO)
            } else {
                Some(args[mid])
            }
        }
        "min" => args.iter().copied().min(),
        "max" => args.iter().copied().max(),
        "gcd" | "lcm" if args.len() == 2 && args.iter().all(|v| v.fract().is_zero()) => {
            let (a, b) = (
                x.normalize().mantissa().abs(),
                args[1].normalize().mantissa().abs(),
            );
            let divisor = gcd(a, b);
            let value = if name == "gcd" || divisor == 0 {
                divisor
            } else {
                (a / divisor).checked_mul(b)?
            };
            Decimal::try_from_i128_with_scale(value, 0).ok()
        }
        "round" if args.len() == 2 && args[1].fract().is_zero() => {
            let places = args[1].to_u32()?;
            (places <= 28).then(|| x.round_dp(places))
        }
        "pow" if args.len() == 2 && args[1].abs() <= Decimal::from(10_000) => {
            Decimal::from_f64(x.to_f64()?.powf(args[1].to_f64()?))
        }
        "log" if args.len() == 2 => {
            let (x, base) = (x.to_f64()?, args[1].to_f64()?);
            (x > 0.0 && base > 0.0 && base != 1.0)
                .then(|| Decimal::from_f64(x.log(base)))
                .flatten()
        }
        "hypot" if args.len() == 2 => Decimal::from_f64(x.to_f64()?.hypot(args[1].to_f64()?)),
        _ if args.len() != 1 => None,
        "factorial" if x.fract().is_zero() && x <= Decimal::from(27) => (1..=x.to_u32()?)
            .try_fold(Decimal::ONE, |product, i| {
                product.checked_mul(Decimal::from(i))
            }),
        "abs" => Some(x.abs()),
        "round" => Some(x.round()),
        "ceil" => Some(x.ceil()),
        "floor" => Some(x.floor()),
        _ => {
            let x = x.to_f64()?;
            let result = match name {
                "sin" => x.sin(),
                "cos" => x.cos(),
                "tan" if x.cos().abs() > 1e-14 => x.tan(),
                "asin" => x.asin(),
                "acos" => x.acos(),
                "atan" => x.atan(),
                "ln" => x.ln(),
                "log" | "log10" => x.log10(),
                "log2" => x.log2(),
                "exp" => x.exp(),
                "degrees" => x.to_degrees(),
                "radians" => x.to_radians(),
                "sqrt" => x.sqrt(),
                "cbrt" => x.cbrt(),
                _ => return None,
            };
            // Suppress residuals at exact quarter-turns (e.g. cos(90°)).
            if matches!(name, "sin" | "cos" | "tan") && result.abs() < 1e-14 && x.abs() > 1.0 {
                return Some(Decimal::ZERO);
            }
            Decimal::from_f64(result)
        }
    }
}
