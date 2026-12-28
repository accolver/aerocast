use super::*;

fn check(cases: &[(&str, &str)]) {
    for &(query, expected) in cases {
        let result =
            evaluate(query, SimWallTime(0)).unwrap_or_else(|| panic!("No answer: {query}"));
        assert_eq!(result.copy_value, expected, "{query}");
        assert!(result.expression.starts_with(query));
    }
}

#[test]
fn percentages_and_direction_of_change() {
    check(&[
        ("What is 12.5 percent of $1,200?", "150"),
        ("20% off 79.95", "63.96"),
        ("150 plus 10%", "165"),
        ("150+10%", "165"),
        ("150-10%", "135"),
        ("decrease 200 by 12%", "176"),
        ("increase 200 by 12%", "224"),
        ("30 is 15% of what?", "200"),
        ("what percentage of 80 is 20?", "25%"),
        ("20 is what % of 80", "25%"),
        ("3 out of 8", "37.5%"),
        ("percent change from 100 to 80", "-20%"),
        ("relative change from 80 to 100", "25%"),
        ("percentage difference between 90 and 110", "20%"),
        ("percent between 110 and 90", "20%"),
    ]);
}

#[test]
fn charges_totals_and_per_person_are_distinct() {
    check(&[
        ("18% tip on 50", "59"),
        ("15% tip on 80", "92"),
        ("tax 8.25% on $100", "8.25"),
        ("50 with 18% tip", "59"),
        ("50 plus 8% tax", "54"),
        ("split 100 between 3 people", "33.33"),
        ("split 100 by 4 with 20% tip", "30"),
        ("100 with 20% tip and 8% tax split 4 ways", "32"),
        ("20% tip on 100 split by 4", "30"),
        ("tip 10.05 at 10%", "1.01"),
    ]);
    let result = Math.inline_query("tip 20% on 80", SimWallTime(0)).unwrap();
    assert_eq!(result.plugin_id, PluginId::new(ID));
    assert_eq!(result.copy_value, "16");
    assert!(result.item.subtitle.unwrap().contains("Total 96"));
}

#[test]
fn interest_and_compounding_intervals() {
    check(&[
        ("simple interest on 1000 at 5% for 2 years", "100"),
        ("interest 1000 at 5% for 6 months", "25"),
        ("compound interest 1000 at 5% for 2 years", "1102.5"),
        ("compound 1000 at 12% for 1 year monthly", "1126.83"),
        (
            "compound 1000 at 12% for 3 months compounded quarterly",
            "1030",
        ),
    ]);
}

#[test]
fn exact_fractions_and_conversions() {
    check(&[
        ("simplify 21/63", "1/3"),
        ("reduce 18/-24", "-3/4"),
        ("0.375 as a fraction", "3/8"),
        ("12.5% to fraction", "1/8"),
        ("3/4 as percent", "75%"),
        ("5/8 to decimal", "0.625"),
        ("3/4 of 80", "60"),
        ("half of 9", "4.5"),
    ]);
}

#[test]
fn natural_operators_and_nested_functions() {
    check(&[
        ("what is 0.1 plus 0.2?", "0.3"),
        ("2 plus 3 times 4", "14"),
        ("subtract 3 from 9", "6"),
        ("20 divided by 5", "4"),
        ("4 squared", "16"),
        ("square root of 81", "9"),
        ("cube root of -8", "-2"),
        ("sin(π/2)", "1"),
        ("cos 60 degrees", "0.5"),
        ("cos(90°)", "0"),
        ("log(81,3)", "4"),
        ("5!", "120"),
        ("round(hypot(3,4) / 3, 2)", "1.67"),
        ("mean(1, 2, max(3, 6))", "3"),
        ("median of 5, 2, 3 and 4", "3.5"),
        ("lcm(12,18)", "36"),
        ("sum of 1,000 and 2,000", "3000"),
        ("average of 1,000 and 2,000", "1500"),
        ("max of 1,000 and 2,000", "2000"),
        ("subtract 1+2 from 10", "7"),
        ("multiply 1+2 by 3+4", "21"),
        ("divide 10 by 2+3", "2"),
        ("add 1+2 to 3*4", "15"),
        ("1+2 to the power of 1+1", "9"),
        ("2 raised to 1+2", "8"),
        ("cos(810°)", "0"),
    ]);
}

#[test]
fn leave_existing_answers_and_unrelated_queries_alone() {
    for query in [
        "2+2",
        "0.1 + 0.2",
        "8 % 3",
        "sqrt(9)",
        "round(1.5)",
        "2*pi",
        "10 to hex",
        "2026",
        "e",
        "tip calculator",
        "10 km to m",
        "30 USD",
        "next friday",
        "3 hours ago",
        "10% of 4 days",
        "100 with 5% tax please",
        "log files",
    ] {
        assert_eq!(evaluate(query, SimWallTime(0)), None, "{query}");
    }
}

#[test]
fn malformed_and_out_of_range_inputs() {
    for query in [
        "percent change from 0 to 5",
        "3 out of 0",
        "simplify 1/0",
        "split 100 by 0",
        "split 100 by 1.5",
        "100 with 2% tax and 3% tax",
        "20% of 1,23",
        "compound 100 at 5% for 1 month yearly",
        "compound 100 at 5% for 1e20 years",
        "sqrt(-1)",
        "log(0)",
        "log(2,1)",
        "log(100,0)",
        "log(100,-2)",
        "log(0,10)",
        "tan(90°)",
        "tan(810°)",
        "mean()",
        "mean(1,)",
        "log(3",
        "28!",
        "factorial(2.5)",
        "gcd(1.5,3)",
        "sin(1) extra",
        "1 divided by 0",
        "100% of 9999999999999999999999999999999999999999999",
    ] {
        assert_eq!(evaluate(query, SimWallTime(0)), None, "{query}");
    }
    let nested = format!("{}1{}", "sin(".repeat(20), ")".repeat(20));
    assert!(evaluate(&nested, SimWallTime(0)).is_none());
    assert!(evaluate(&format!("{}5!", "calculate ".repeat(30)), SimWallTime(0)).is_none());
}
