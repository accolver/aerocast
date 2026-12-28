use super::{CalcResult, Decimal, LENGTH, SPEED, TIME, VOLUME, answer, find};

// One unit represents numerator / denominator in the reference dimension.
// For reciprocal units (pace, consumption) the quantity scales the denominator.
struct Rate {
    symbol: &'static str,
    numerator: Decimal,
    denominator: Decimal,
    inverse: bool,
}

impl Rate {
    fn convert(&self, value: Decimal, to: &Self) -> Option<Decimal> {
        if (self.inverse || to.inverse) && value <= Decimal::ZERO {
            return None;
        }
        let mut top = self.numerator.checked_mul(to.denominator)?;
        let mut bottom = self.denominator.checked_mul(to.numerator)?;
        if to.inverse {
            std::mem::swap(&mut top, &mut bottom);
        }
        if self.inverse == to.inverse {
            top = top.checked_mul(value)?;
        } else {
            bottom = bottom.checked_mul(value)?;
        }
        top.checked_div(bottom)
    }
}

fn speed(name: &str) -> Option<Rate> {
    if let Some((symbol, metres)) = find(SPEED, name) {
        return Some(Rate {
            symbol,
            numerator: metres,
            denominator: 3600.into(),
            inverse: false,
        });
    }
    let (symbol, distance, seconds) = match name {
        "min/km"
        | "min/km pace"
        | "minutes per kilometer"
        | "min per km"
        | "per km"
        | "per kilometer"
        | "/km"
        | "pace" => ("min/km", "km", 60),
        "min/mi" | "min/mile" | "minutes per mile" | "min per mile" | "per mile" | "per mi"
        | "/mi" | "/mile" => ("min/mi", "mi", 60),
        "s/km" | "sec/km" => ("s/km", "km", 1),
        "s/mi" | "sec/mi" => ("s/mi", "mi", 1),
        _ => return None,
    };
    Some(Rate {
        symbol,
        numerator: find(LENGTH, distance)?.1,
        denominator: seconds.into(),
        inverse: true,
    })
}

fn pace(input: &str, value: Decimal, source: Rate, target: Rate) -> Option<CalcResult> {
    let converted = source.convert(value, &target)?;
    let mut result = answer(input, converted, target.symbol);
    if target.symbol.starts_with("min/") {
        let total = converted.checked_mul(60.into())?.round_dp(0);
        if !total.is_zero() {
            let minutes = total.checked_div(60.into())?.trunc();
            let seconds = total.checked_rem(60.into())?.normalize();
            result.formatted = format!("{minutes}:{seconds:02} {}", target.symbol);
        }
    }
    Some(result)
}

pub(super) fn clock_pace(
    input: &str,
    seconds: Decimal,
    suffix: &str,
    to: &str,
) -> Option<CalcResult> {
    let mut source = speed(suffix)?;
    if !source.symbol.starts_with("min/") {
        return None;
    }
    source.denominator = Decimal::ONE;
    pace(input, seconds, source, speed(to)?)
}

fn fuel(name: &str) -> Option<Rate> {
    let (symbol, distance, volume, inverse) = match name {
        "mpg" | "mpg us" | "us mpg" | "mpg (us)" | "mi/gal" | "miles per gallon" => {
            ("mpg", "mi", "gal", false)
        }
        "mpg uk"
        | "uk mpg"
        | "mpg (uk)"
        | "imp mpg"
        | "mpg imp"
        | "imperial mpg"
        | "mpg imperial"
        | "miles per imperial gallon" => ("mpg UK", "mi", "imp gal", false),
        "km/l" | "kpl" | "kilometers per liter" => ("km/L", "km", "l", false),
        "mi/l" | "miles per liter" => ("mi/L", "mi", "l", false),
        "l/100km" | "l/100 km" | "liters per 100 km" | "liters per 100 kilometers" => {
            ("L/100km", "km", "l", true)
        }
        "gal/100mi" | "gal/100 mi" => ("gal/100mi", "mi", "gal", true),
        _ => return None,
    };
    let distance = find(LENGTH, distance)?.1;
    Some(Rate {
        symbol,
        numerator: if inverse {
            distance.checked_mul(100.into())?
        } else {
            distance
        },
        denominator: find(VOLUME, volume)?.1,
        inverse,
    })
}

fn flow(name: &str) -> Option<(String, Decimal, Decimal)> {
    let name = match name {
        "gpm" => "gal/min",
        "gph" => "gal/h",
        "lpm" => "l/min",
        "lps" => "l/s",
        "lph" => "l/h",
        "cfm" => "ft3/min",
        "cfs" => "ft3/s",
        _ => name,
    };
    let (volume, time) = name.split_once('/').or_else(|| name.split_once(" per "))?;
    let (v, litres) = find(VOLUME, volume.trim())?;
    let (t, seconds) = find(TIME, time.trim())?;
    Some((format!("{v}/{t}"), litres, seconds))
}

pub(super) fn eval(input: &str, value: Decimal, from: &str, to: &str) -> Option<CalcResult> {
    if let Some(source) = speed(from) {
        return pace(input, value, source, speed(to)?);
    }
    if let Some(source) = fuel(from) {
        let target = fuel(to)?;
        if value <= Decimal::ZERO {
            return None;
        }
        return Some(answer(
            input,
            source.convert(value, &target)?,
            target.symbol,
        ));
    }
    let (_, volume, time) = flow(from)?;
    let (symbol, target_volume, target_time) = flow(to)?;
    let result = value
        .checked_mul(volume)?
        .checked_mul(target_time)?
        .checked_div(time.checked_mul(target_volume)?)?;
    Some(answer(input, result, &symbol))
}
