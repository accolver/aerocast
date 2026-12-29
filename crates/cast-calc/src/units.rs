//! Local unit conversion. Each group shares one reference unit, so adding a
//! unit makes it convertible to every other unit in that group.
use super::{CalcResult, Decimal};

mod compound;
mod rates;

// Display symbol, reference units per unit, alternate spellings.
type Unit = (&'static str, &'static str, &'static str);

// Length (metres)
const LENGTH: &[Unit] = &[
    ("nm", "0.000000001", "nanometer|nanometers"),
    (
        "µm",
        "0.000001",
        "um|μm|micron|microns|micrometer|micrometers",
    ),
    ("mm", "0.001", "millimeter|millimeters"),
    ("cm", "0.01", "centimeter|centimeters"),
    ("dm", "0.1", "decimeter|decimeters"),
    ("m", "1", "meter|meters"),
    ("km", "1000", "kilometer|kilometers"),
    ("in", "0.0254", "inch|inches|\"|″|”"),
    ("ft", "0.3048", "foot|feet|'|′|’"),
    ("yd", "0.9144", "yard|yards|yds"),
    ("mi", "1609.344", "mile|miles"),
    ("nmi", "1852", "nautical mile|nautical miles"),
    ("au", "149597870700", "astronomical unit|astronomical units"),
    (
        "ly",
        "9460730472580800",
        "light year|light years|lightyear|lightyears",
    ),
];

// Mass (grams)
const MASS: &[Unit] = &[
    ("µg", "0.000001", "ug|μg|mcg|microgram|micrograms"),
    ("mg", "0.001", "milligram|milligrams"),
    ("g", "1", "gram|grams"),
    ("kg", "1000", "kilogram|kilograms|kilo|kilos|kgs"),
    ("t", "1000000", "tonne|tonnes|metric ton|metric tons"),
    ("oz", "28.349523125", "ounce|ounces"),
    ("lb", "453.59237", "pound|pounds|lbs"),
    ("st", "6350.29318", "stone|stones"),
    (
        "US ton",
        "907184.74",
        "ton|tons|us tons|short ton|short tons",
    ),
    (
        "long ton",
        "1016046.9088",
        "long tons|imperial ton|imperial tons",
    ),
    ("ct", "0.2", "carat|carats"),
    ("ozt", "31.1034768", "troy ounce|troy ounces"),
];
// Area (square metres)
const AREA: &[Unit] = &[
    ("mm²", "0.000001", "sq mm|sq millimeter|sq millimeters"),
    ("cm²", "0.0001", "sq cm|sq centimeter|sq centimeters"),
    ("m²", "1", "sq m|sqm|sq meter|sq meters"),
    ("km²", "1000000", "sq km|sq kilometer|sq kilometers"),
    ("ha", "10000", "hectare|hectares"),
    ("in²", "0.00064516", "sq in|sq inch|sq inches"),
    ("ft²", "0.09290304", "sq ft|sqft|sq foot|sq feet"),
    ("yd²", "0.83612736", "sq yd|sq yard|sq yards"),
    ("acre", "4046.8564224", "ac|acres"),
    ("mi²", "2589988.110336", "sq mi|sq mile|sq miles"),
];

// Volume (litres). Unqualified cooking measures are US customary.
const VOLUME: &[Unit] = &[
    ("µL", "0.000001", "ul|μl|microliter|microliters"),
    (
        "mL",
        "0.001",
        "milliliter|milliliters|cc|cm3|cu cm|cu centimeter|cu centimeters",
    ),
    ("cL", "0.01", "centiliter|centiliters"),
    ("dL", "0.1", "deciliter|deciliters"),
    ("L", "1", "liter|liters|dm3"),
    ("m³", "1000", "cu m|cu meter|cu meters"),
    ("in³", "0.016387064", "cu in|cu inch|cu inches"),
    ("ft³", "28.316846592", "cu ft|cu foot|cu feet"),
    ("yd³", "764.554857984", "cu yd|cu yard|cu yards"),
    ("tsp", "0.00492892159375", "teaspoon|teaspoons"),
    ("tbsp", "0.01478676478125", "tablespoon|tablespoons"),
    (
        "fl oz",
        "0.0295735295625",
        "floz|fluid ounce|fluid ounces|us fl oz",
    ),
    ("cup", "0.2365882365", "cups|us cup|us cups"),
    ("pt", "0.473176473", "pint|pints|us pint|us pints"),
    ("qt", "0.946352946", "quart|quarts|us quart|us quarts"),
    (
        "gal",
        "3.785411784",
        "gallon|gallons|us gal|us gallon|us gallons",
    ),
    ("metric cup", "0.25", "metric cups"),
    (
        "imp fl oz",
        "0.0284130625",
        "imperial fluid ounce|imperial fluid ounces|uk fl oz",
    ),
    (
        "imp pt",
        "0.56826125",
        "imperial pint|imperial pints|uk pint|uk pints",
    ),
    (
        "imp gal",
        "4.54609",
        "imperial gallon|imperial gallons|uk gallon|uk gallons|uk gal",
    ),
];

// Time (seconds)
const TIME: &[Unit] = &[
    ("ns", "0.000000001", "nanosecond|nanoseconds"),
    ("µs", "0.000001", "μs|us|microsecond|microseconds"),
    ("ms", "0.001", "millisecond|milliseconds"),
    ("s", "1", "sec|secs|second|seconds"),
    ("min", "60", "mins|minute|minutes"),
    ("h", "3600", "hr|hrs|hour|hours"),
    ("d", "86400", "day|days"),
    ("wk", "604800", "week|weeks|wks"),
    ("fortnight", "1209600", "fortnights"),
    ("yr", "31536000", "year|years|yrs"),
];

// Speed (metres per hour)
const SPEED: &[Unit] = &[
    ("m/s", "3600", "mps|meter per second|meters per second"),
    (
        "km/h",
        "1000",
        "kph|kmh|kilometer per hour|kilometers per hour",
    ),
    ("mph", "1609.344", "mi/h|mile per hour|miles per hour"),
    ("ft/s", "1097.28", "fps|foot per second|feet per second"),
    ("kn", "1852", "kt|kts|knot|knots"),
];

const GROUPS: &[&[Unit]] = &[
    LENGTH,
    MASS,
    AREA,
    VOLUME,
    TIME,
    SPEED,
    STORAGE,
    TRANSFER,
    // Pixel density (pixels per inch)
    &[
        ("ppi", "1", "dpi|px/in|pixels per inch|dots per inch"),
        ("ppcm", "2.54", "dpcm|px/cm|pixels per centimeter"),
    ],
    // Angles (degrees)
    &[
        ("°", "1", "deg|degree|degrees"),
        ("rad", "57.29577951308232087679815481", "radian|radians"),
        ("turn", "360", "turns|revolution|revolutions"),
        ("gon", "0.9", "grad|gradian|gradians"),
    ],
    // Pressure (pascals)
    &[
        ("Pa", "1", "pascal|pascals"),
        (
            "hPa",
            "100",
            "mbar|millibar|millibars|hectopascal|hectopascals",
        ),
        ("kPa", "1000", "kilopascal|kilopascals"),
        ("MPa", "1000000", "megapascal|megapascals"),
        ("bar", "100000", "bars"),
        ("atm", "101325", "atmosphere|atmospheres"),
        ("psi", "6894.75729316836", "pounds per sq inch"),
        ("mmHg", "133.322387415", "mm hg"),
        ("inHg", "3386.389", "in hg"),
    ],
    // Energy (joules)
    &[
        ("J", "1", "joule|joules"),
        ("kJ", "1000", "kilojoule|kilojoules"),
        ("MJ", "1000000", "megajoule|megajoules"),
        ("cal", "4.184", "calorie|calories"),
        ("kcal", "4184", "kilocalorie|kilocalories|food calories"),
        ("Wh", "3600", "watt hour|watt hours"),
        ("kWh", "3600000", "kilowatt hour|kilowatt hours"),
        (
            "BTU",
            "1055.05585262",
            "btus|british thermal unit|british thermal units",
        ),
    ],
    // Power (watts)
    &[
        ("mW", "0.001", "milliwatt|milliwatts"),
        ("W", "1", "watt|watts"),
        ("kW", "1000", "kilowatt|kilowatts"),
        ("MW", "1000000", "megawatt|megawatts"),
        ("GW", "1000000000", "gigawatt|gigawatts"),
        ("hp", "745.69987158227022", "horsepower"),
    ],
    // Force (newtons)
    &[
        ("N", "1", "newton|newtons"),
        ("kN", "1000", "kilonewton|kilonewtons"),
        ("lbf", "4.4482216152605", "pound force|pounds force"),
        ("kgf", "9.80665", "kilogram force"),
    ],
    // Frequency (cycles per minute)
    &[
        ("Hz", "60", "hertz"),
        ("kHz", "60000", "kilohertz"),
        ("MHz", "60000000", "megahertz"),
        ("GHz", "60000000000", "gigahertz"),
        ("rpm", "1", "revolutions per minute"),
    ],
    // Torque (newton metres)
    &[
        ("N·m", "1", "n m|newton meter|newton meters"),
        (
            "lb·ft",
            "1.3558179483314004",
            "lb-ft|ft-lb|ft lb|lb ft|pound feet|foot pounds",
        ),
        ("lb·in", "0.1129848290276167", "lb-in|in-lb|inch pounds"),
    ],
    // Density (kilograms per cubic metre)
    &[
        ("kg/m³", "1", "kg/m3|kilograms per cu meter"),
        ("g/cm³", "1000", "g/cm3|g/ml|kg/l|grams per cu centimeter"),
        ("g/L", "1", "grams per liter"),
        ("lb/ft³", "16.01846337396014", "lb/ft3|pounds per cu foot"),
    ],
    // Electrical quantities
    &[
        ("µA", "0.000001", "ua|μa|microamp|microamps"),
        ("mA", "0.001", "milliamp|milliamps|milliamperes"),
        ("A", "1", "amp|amps|ampere|amperes"),
    ],
    &[
        ("mV", "0.001", "millivolt|millivolts"),
        ("V", "1", "volt|volts"),
        ("kV", "1000", "kilovolt|kilovolts"),
    ],
    &[
        ("mAh", "0.001", "milliamp hours"),
        ("Ah", "1", "amp hours|ampere hours"),
    ],
];

// Storage (bits)
const STORAGE: &[Unit] = &[
    ("bit", "1", "bits"),
    ("B", "8", "byte|bytes"),
    ("kbit", "1000", "kilobit|kilobits"),
    ("Mbit", "1000000", "megabit|megabits"),
    ("Gbit", "1000000000", "gigabit|gigabits"),
    ("KB", "8000", "kilobyte|kilobytes"),
    ("MB", "8000000", "megabyte|megabytes"),
    ("GB", "8000000000", "gigabyte|gigabytes"),
    ("TB", "8000000000000", "terabyte|terabytes"),
    ("PB", "8000000000000000", "petabyte|petabytes"),
    ("KiB", "8192", "kibibyte|kibibytes"),
    ("MiB", "8388608", "mebibyte|mebibytes"),
    ("GiB", "8589934592", "gibibyte|gibibytes"),
    ("TiB", "8796093022208", "tebibyte|tebibytes"),
    ("PiB", "9007199254740992", "pebibyte|pebibytes"),
    ("Tbit", "1000000000000", "terabit|terabits"),
];

// Transfer rates (bits per second)
const TRANSFER: &[Unit] = &[
    ("bps", "1", "bit/s|bits per second"),
    ("kbps", "1000", "kbit/s|kilobits per second"),
    ("Mbps", "1000000", "mbit/s|megabits per second"),
    ("Gbps", "1000000000", "gbit/s|gigabits per second"),
    ("B/s", "8", "bytes per second"),
    ("KB/s", "8000", "kilobytes per second"),
    ("MB/s", "8000000", "megabytes per second"),
    ("GB/s", "8000000000", "gigabytes per second"),
    ("Tbps", "1000000000000", "tbit/s|terabits per second"),
    ("TB/s", "8000000000000", "terabytes per second"),
    ("KiB/s", "8192", "kibibytes per second"),
    ("MiB/s", "8388608", "mebibytes per second"),
    ("GiB/s", "8589934592", "gibibytes per second"),
];

fn normalize(raw: &str) -> String {
    // Preserve significant case before folding common lowercase abbreviations.
    match raw {
        "b" => "bit".into(),
        "Kb" | "kb" => "kbit".into(),
        "Mb" => "mbit".into(),
        "Gb" => "gbit".into(),
        "Tb" => "tbit".into(),
        "Bps" => "b/s".into(),
        "KBps" | "kBps" => "kb/s".into(),
        "MBps" => "mb/s".into(),
        "GBps" => "gb/s".into(),
        "TBps" => "tb/s".into(),
        "b/s" => "bps".into(),
        "kb/s" | "Kb/s" => "kbps".into(),
        "Mb/s" => "mbps".into(),
        "Gb/s" => "gbps".into(),
        "Tb/s" => "tbps".into(),
        "MW" => "megawatt".into(),
        "kN" => "kilonewton".into(),
        "Cal" => "kcal".into(),
        _ => raw
            .to_lowercase()
            .replace("metre", "meter")
            .replace("litre", "liter")
            .replace("square ", "sq ")
            .replace("cubic ", "cu ")
            .replace("^2", "2")
            .replace("^3", "3")
            .replace('²', "2")
            .replace('³', "3"),
    }
}

fn find(group: &[Unit], name: &str) -> Option<(&'static str, Decimal)> {
    let &(symbol, factor, _) = group.iter().find(|(symbol, _, aliases)| {
        (!matches!(*symbol, "MW" | "kN") && symbol.eq_ignore_ascii_case(name))
            || (name.ends_with(['2', '3'])
                && symbol.ends_with(['²', '³'])
                && normalize(symbol) == name)
            || aliases.split('|').any(|a| a == name)
    })?;
    Some((symbol, Decimal::from_str_exact(factor).ok()?))
}

fn temperature(name: &str) -> Option<&'static str> {
    let name = name
        .strip_prefix("degrees ")
        .or_else(|| name.strip_prefix("degree "))
        .unwrap_or(name);
    match name.trim_start_matches('°').trim() {
        "c" | "celsius" | "centigrade" | "℃" => Some("°C"),
        "f" | "fahrenheit" | "℉" => Some("°F"),
        "k" | "kelvin" | "kelvins" => Some("K"),
        "r" | "rankine" => Some("°R"),
        _ => None,
    }
}

fn convert(value: Decimal, from: &str, to: &str) -> Option<(Decimal, &'static str)> {
    if let Some(target) = temperature(to) {
        let source = match (from, target) {
            ("" | "°" | "degrees", "°C") => "°F",
            ("" | "°" | "degrees", "°F") => "°C",
            _ => temperature(from)?,
        };
        let ice = Decimal::from(32);
        let kelvin = Decimal::new(27315, 2);
        let rankine = Decimal::new(49167, 2);
        let five = Decimal::from(5);
        let nine = Decimal::from(9);
        // Nine times Celsius keeps 5/9 exact through both offsets.
        let scaled = match source {
            "°C" => value.checked_mul(nine)?,
            "°F" => value.checked_sub(ice)?.checked_mul(five)?,
            "K" => value.checked_sub(kelvin)?.checked_mul(nine)?,
            "°R" => value.checked_sub(rankine)?.checked_mul(five)?,
            _ => return None,
        };
        let result = match target {
            "°C" => scaled.checked_div(nine)?,
            "°F" => scaled.checked_div(five)?.checked_add(ice)?,
            "K" => scaled.checked_div(nine)?.checked_add(kelvin)?,
            "°R" => scaled.checked_div(five)?.checked_add(rankine)?,
            _ => return None,
        };
        return Some((result, target));
    }
    for group in GROUPS {
        if let Some((_, source)) = find(group, from) {
            let (symbol, target) = find(group, to)?;
            return Some((value.checked_mul(source)?.checked_div(target)?, symbol));
        }
    }
    None
}

fn number(input: &str) -> Option<(Decimal, &str)> {
    let end = input
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | '+' | '-'))
        .unwrap_or(input.len());
    Some((
        Decimal::from_str_exact(&input[..end]).ok()?,
        input[end..].trim_start(),
    ))
}

fn rounded_value(result: Decimal) -> Decimal {
    let rounded = result.round_dp(4);
    if rounded.is_zero() { result } else { rounded }
}

fn answer(input: &str, result: Decimal, symbol: &str) -> CalcResult {
    let copy_value = rounded_value(result).normalize().to_string();
    CalcResult {
        expression: input.into(),
        formatted: format!("{copy_value} {symbol}"),
        copy_value,
        category: "Unit Conversion".into(),
    }
}

pub(super) fn eval(input: &str, font_px: u16) -> Option<CalcResult> {
    let (value, rest) = number(input)?;
    let rest = rest.replace('@', " at ");
    let words: Vec<_> = rest.split_whitespace().collect();
    let at = words.iter().position(|s| s.eq_ignore_ascii_case("at"));
    // Work backwards so the first "in" in "12 in in feet" means inches.
    let split = words
        .iter()
        .enumerate()
        .rfind(|(i, word)| {
            *i + 1 < words.len()
                && Some(*i + 1) != at
                && match word.to_ascii_lowercase().as_str() {
                    "to" | "in" | "into" => true,
                    "i'm" | "i’m" => *i == 0,
                    _ => false,
                }
        })
        .map(|(i, _)| i);
    let (from, to, context) = match (split, at) {
        (Some(i), None) => (&words[..i], &words[i + 1..], None),
        (Some(i), Some(a)) if a < i => (&words[..a], &words[i + 1..], Some(&words[a + 1..i])),
        (Some(i), Some(a)) => (&words[..i], &words[i + 1..a], Some(&words[a + 1..])),
        (None, Some(a)) => (&words[..a], &words[..0], Some(&words[a + 1..])),
        _ => return None,
    };
    let from = normalize(&from.join(" "));
    let to = normalize(&to.join(" "));
    let context = context.map(|words| words.join(" "));
    if let Some(raw) = &context {
        let (amount, unit) = number(raw)?;
        let unit = normalize(unit);
        if let Some((_, bits)) = find(STORAGE, &from) {
            let (_, rate) = find(TRANSFER, &unit)?;
            if value < Decimal::ZERO || amount <= Decimal::ZERO {
                return None;
            }
            let seconds = value
                .checked_mul(bits)?
                .checked_div(amount.checked_mul(rate)?)?;
            return compound::duration(input, seconds, &to);
        }
        return compound::css(input, value, &from, &to, font_px, Some((amount, &unit)));
    }
    if let Some((result, symbol)) = convert(value, &from, &to) {
        return Some(answer(input, result, symbol));
    }
    compound::css(input, value, &from, &to, font_px, None)
        .or_else(|| compound::mixed(input, value, &from, &to))
        .or_else(|| rates::eval(input, value, &from, &to))
}

#[cfg(test)]
mod examples;

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::SimWallTime;

    #[test]
    fn launcher_examples_and_temperature_offsets() {
        for (input, expected) in [
            ("32 I'm Celsius", "0 °C"),
            ("32 I’m Celsius", "0 °C"),
            ("32 in Celsius", "0 °C"),
            ("0 in Fahrenheit", "32 °F"),
            ("212°F to K", "373.15 K"),
            ("-40 degrees Celsius in fahrenheit", "-40 °F"),
            ("491.67 °R in kelvin", "273.15 K"),
            ("12 inches in feet", "1 ft"),
            ("12 in in ft", "1 ft"),
            ("12in IN Feet", "1 ft"),
            ("1 foot to in", "12 in"),
            ("2.54cm to inches", "1 in"),
        ] {
            let answer = crate::eval(input, SimWallTime(0)).unwrap_or_else(|| panic!("{input}"));
            assert_eq!(answer.formatted, expected, "{input}");
            assert_eq!(answer.copy_value, expected.split_once(' ').unwrap().0);
        }
    }

    #[test]
    fn reference_values_across_dimensions() {
        for (input, expected) in [
            ("1 mile in yards", "1760 yd"),
            ("2 stone to lbs", "28 lb"),
            ("1 acre in square feet", "43560 ft²"),
            ("1 m^2 to cm²", "10000 cm²"),
            ("1 cubic metre to litres", "1000 L"),
            ("3 tsp in tablespoons", "1 tbsp"),
            ("1 imperial gallon to ml", "4546.09 mL"),
            ("1 day into minutes", "1440 min"),
            ("36 km/h to meters per second", "10 m/s"),
            ("1 kn to km/h", "1.852 km/h"),
            ("180 degrees to radians", "3.1416 rad"),
            ("1 atm in kpa", "101.325 kPa"),
            ("1 kWh in joules", "3600000 J"),
            ("1 MW in mW", "1000000000 mW"),
            ("1 kN to newtons", "1000 N"),
            ("120 rpm to Hz", "2 Hz"),
            ("1 ft-lb to N·m", "1.3558 N·m"),
            ("1 g/cm3 to kg/m³", "1000 kg/m³"),
            ("1000 mA to amps", "1 A"),
            ("1 volt in mV", "1000 mV"),
            ("500 mAh in Ah", "0.5 Ah"),
            ("1 GiB in MiB", "1024 MiB"),
            ("8 Mb to MB", "1 MB"),
            ("80 Mbps in MB/s", "10 MB/s"),
            ("1 nm in meters", "0.000000001 m"),
        ] {
            assert_eq!(
                eval(input, 16).unwrap_or_else(|| panic!("{input}")).formatted,
                expected,
                "{input}"
            );
        }
    }

    #[test]
    fn no_cross_dimension_or_ambiguous_conversions() {
        for input in [
            "1 kg in meters",
            "12 in feet",
            "10 to kelvin",
            "3 ft in",
            "1 cup to g",
            "1 hour to Hz",
            "invalid in Celsius",
            "79228162514264337593543950335 km to m",
        ] {
            assert!(crate::eval(input, SimWallTime(0)).is_none(), "{input}");
        }
    }

    #[test]
    fn every_symbol_resolves_to_its_own_scale() {
        for group in GROUPS {
            for &(symbol, factor, _) in *group {
                let name = normalize(symbol);
                assert_eq!(
                    find(group, &name),
                    Some((symbol, Decimal::from_str_exact(factor).unwrap()))
                );
                assert_eq!(
                    convert(Decimal::ONE, &name, &name),
                    Some((Decimal::ONE, symbol))
                );
            }
        }
    }
}
