use cast_platform::SimWallTime;

#[test]
fn offline_launcher_conversions() {
    for (input, expected) in [
        ("6'2\" in cm", "187.96 cm"),
        ("6′ 2″ to meters", "1.8796 m"),
        ("5 feet 10.5 inches to cm", "179.07 cm"),
        ("6 ft 2 in in inches", "74 in"),
        ("187.96 cm in ft in", "6′ 2″"),
        ("1.5rem in px", "24 px"),
        ("24px to em at 12px", "2 em"),
        ("2 em @ 18 px to pixels", "36 px"),
        ("96px in inches", "1 in"),
        ("300 px to in at 300 ppi", "1 in"),
        ("2.54cm at 144dpi in px", "144 px"),
        ("12pt in px", "16 px"),
        ("254ppi to ppcm", "100 ppcm"),
        ("1h30m in minutes", "90 min"),
        ("1 day 2 hours and 30 minutes in hours", "26.5 h"),
        ("-1h 15min to minutes", "-75 min"),
        ("2m30s to ms", "150000 ms"),
        ("1:02:03.5 to seconds", "3723.5 s"),
        ("3661 seconds to hms", "01:01:01"),
        ("5:00 min/km to km/h", "12 km/h"),
        ("7:30/mi in mph", "8 mph"),
        ("7m30s/mi in mph", "8 mph"),
        ("5:00 per km in mph", "7.4565 mph"),
        ("5 min/km to min/mi", "8:03 min/mi"),
        ("12 km/h in min/km", "5:00 min/km"),
        ("10 mph in s/mi", "360 s/mi"),
        ("1 TB at 100 Mbps", "22 h 13 min 20 s"),
        ("1TB @ 100Mbps in hours", "22.2222 h"),
        ("1 GiB at 2 MiB/s to seconds", "512 s"),
        ("1 GB at 100 MBps in seconds", "10 s"),
        ("1 GB at 100 Mb/s in seconds", "80 s"),
        ("1 m³/h to L/min", "16.6667 L/min"),
        ("1 gpm to litres per minute", "3.7854 L/min"),
        ("1 imperial gallon per minute in L/min", "4.5461 L/min"),
        ("1 cfm in L/s", "0.4719 L/s"),
        ("30 mpg in L/100km", "7.8405 L/100km"),
        ("30 mpg UK in l/100 km", "9.416 L/100km"),
        ("30 mpg to UK mpg", "36.0285 mpg UK"),
        ("8 L/100km to mpg", "29.4018 mpg"),
        ("8 L/100km to km/L", "12.5 km/L"),
    ] {
        let result = crate::eval(input, SimWallTime(0)).unwrap_or_else(|| panic!("{input}"));
        assert_eq!(result.formatted, expected, "{input}");
        assert_eq!(result.category, "Unit Conversion");
        assert_eq!(result.expression, input);
    }
}

#[test]
fn compound_displays_copy_numeric_values() {
    for (input, expected) in [
        ("1 TB at 100 Mbps", "80000"),
        ("187.96 cm to feet and inches", "6.1667"),
        ("8 mph to min/mi", "7.5"),
    ] {
        assert_eq!(super::eval(input, 16).unwrap().copy_value, expected);
    }
}

#[test]
fn malformed_or_incompatible_quantities() {
    for input in [
        "6 ft 2 kg in cm",
        "6'2\" extra in cm",
        "1 m in seconds",
        "1h2h in minutes",
        "1h 5 in seconds",
        "1h 5kg in minutes",
        "1:60:00 in hours",
        "0:00/km to mph",
        "5:70/km to mph",
        "0 mph to min/mi",
        "2rem to px at 0px",
        "12px at -300ppi to cm",
        "1 TB at 0 Mbps",
        "1 TB at 10 MB",
        "1 GB at 10 Mbps in meters",
        "1 kg at 10 Mbps",
        "1 m³/h to m/s",
        "0 mpg to L/100km",
        "-8 L/100km to mpg",
        "79228162514264337593543950335 TB at 1 Mbps",
    ] {
        assert!(super::eval(input, 16).is_none(), "{input}");
    }
}
