#![forbid(unsafe_code)]

//! Pure deterministic inline calculator, unit converter, and programmer base evaluator (`builtin.calc`).
//! Enforces strict DoS bounds (`<= 256` chars, AST depth `<= 32`, nodes `<= 128`, `|exp| <= 10_000`)
//! and uses `rust_decimal::Decimal` for exact base-10 arithmetic (`0.1 + 0.2 == 0.3`).

use cast_platform::SimWallTime;
use rust_decimal::prelude::*;
use serde::{Deserialize, Serialize};

const MAX_INPUT_LEN: usize = 256;
const MAX_AST_DEPTH: usize = 32;
const MAX_AST_NODES: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalcResult {
    pub expression: String,
    pub formatted: String,
    pub copy_value: String,
    pub category: String,
}

/// Evaluates an inline expression deterministically with zero I/O or OS clock reads.
pub fn eval(input: &str, _wall_now: SimWallTime) -> Option<CalcResult> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_INPUT_LEN {
        return None;
    }

    if let Some(res) = eval_programmer_base(trimmed) {
        return Some(res);
    }
    if let Some(res) = eval_unit_conversion(trimmed) {
        return Some(res);
    }

    // Only treat as math if it contains at least one operator, parenthesis, or known function
    // so plain numbers like "2026" don't hijack app search unnecessarily.
    let has_math_syntax = trimmed.chars().any(|c| matches!(c, '+' | '-' | '*' | '/' | '^' | '%' | '(' | ')'))
        || trimmed.starts_with("sqrt(")
        || trimmed.starts_with("abs(")
        || trimmed.starts_with("round(");
    if !has_math_syntax {
        return None;
    }

    let tokens = tokenize(trimmed)?;
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        nodes: 0,
    };
    let val = parser.parse_expr(0)?;
    if parser.pos != tokens.len() {
        return None;
    }
    let normalized = val.normalize();
    let formatted = normalized.to_string();
    Some(CalcResult {
        expression: trimmed.to_string(),
        formatted: formatted.clone(),
        copy_value: formatted,
        category: "Calculator".to_string(),
    })
}

fn eval_programmer_base(input: &str) -> Option<CalcResult> {
    let lower = input.to_ascii_lowercase();
    let (lhs, target) = lower.split_once(" to ")?;
    let lhs = lhs.trim();
    let target = target.trim();

    let value: i128 = if let Some(hex) = lhs.strip_prefix("0x") {
        i128::from_str_radix(hex, 16).ok()?
    } else if let Some(bin) = lhs.strip_prefix("0b") {
        i128::from_str_radix(bin, 2).ok()?
    } else if let Some(oct) = lhs.strip_prefix("0o") {
        i128::from_str_radix(oct, 8).ok()?
    } else {
        lhs.parse::<i128>().ok()?
    };

    let formatted = match target {
        "hex" | "hexadecimal" => format!("0x{value:x}"),
        "dec" | "decimal" => value.to_string(),
        "bin" | "binary" => format!("0b{value:b}"),
        "oct" | "octal" => format!("0o{value:o}"),
        _ => return None,
    };

    Some(CalcResult {
        expression: input.to_string(),
        formatted: formatted.clone(),
        copy_value: formatted,
        category: "Base Conversion".to_string(),
    })
}

fn eval_unit_conversion(input: &str) -> Option<CalcResult> {
    let lower = input.to_ascii_lowercase();
    let (lhs, to_unit_raw) = lower.split_once(" to ").or_else(|| lower.split_once(" in "))?;
    let to_unit = to_unit_raw.trim();
    let mut parts = lhs.trim().split_whitespace();
    let num_str = parts.next()?;
    let from_unit = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let val = Decimal::from_str(num_str).ok()?;

    // Temperature
    let converted = match (from_unit, to_unit) {
        ("c" | "celsius", "f" | "fahrenheit") => Some((val * Decimal::from(9) / Decimal::from(5) + Decimal::from(32), "°F")),
        ("f" | "fahrenheit", "c" | "celsius") => Some(((val - Decimal::from(32)) * Decimal::from(5) / Decimal::from(9), "°C")),
        ("c" | "celsius", "k" | "kelvin") => Some((val + Decimal::from_str("273.15").ok()?, "K")),
        ("k" | "kelvin", "c" | "celsius") => Some((val - Decimal::from_str("273.15").ok()?, "°C")),
        // Mass
        ("lb" | "lbs", "kg") => Some((val * Decimal::from_str("0.45359237").ok()?, "kg")),
        ("kg", "lb" | "lbs") => Some((val / Decimal::from_str("0.45359237").ok()?, "lb")),
        // Length
        ("km", "mi" | "miles") => Some((val * Decimal::from_str("0.62137119").ok()?, "mi")),
        ("mi" | "miles", "km") => Some((val * Decimal::from_str("1.609344").ok()?, "km")),
        ("cm", "in" | "inches") => Some((val / Decimal::from_str("2.54").ok()?, "in")),
        ("in" | "inches", "cm") => Some((val * Decimal::from_str("2.54").ok()?, "cm")),
        ("ft" | "feet", "m" | "meters") => Some((val * Decimal::from_str("0.3048").ok()?, "m")),
        ("m" | "meters", "ft" | "feet") => Some((val / Decimal::from_str("0.3048").ok()?, "ft")),
        // Data sizes
        ("mib", "gb") => Some((val * Decimal::from(1_048_576) / Decimal::from(1_000_000_000), "GB")),
        ("gb", "mib") => Some((val * Decimal::from(1_000_000_000) / Decimal::from(1_048_576), "MiB")),
        ("mb", "gb") => Some((val / Decimal::from(1000), "GB")),
        ("gb", "mb") => Some((val * Decimal::from(1000), "MB")),
        _ => None,
    }?;

    let rounded = converted.0.round_dp(4).normalize();
    let copy_value = rounded.to_string();
    let formatted = format!("{copy_value} {}", converted.1);
    Some(CalcResult {
        expression: input.to_string(),
        formatted,
        copy_value,
        category: "Unit Conversion".to_string(),
    })
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Num(Decimal),
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Percent,
    LParen,
    RParen,
    Ident(String),
}

fn tokenize(s: &str) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'+' => { out.push(Token::Plus); i += 1; }
            b'-' => { out.push(Token::Minus); i += 1; }
            b'*' => { out.push(Token::Star); i += 1; }
            b'/' => { out.push(Token::Slash); i += 1; }
            b'^' => { out.push(Token::Caret); i += 1; }
            b'%' => { out.push(Token::Percent); i += 1; }
            b'(' => { out.push(Token::LParen); i += 1; }
            b')' => { out.push(Token::RParen); i += 1; }
            b'0'..=b'9' | b'.' => {
                let start = i;
                let mut seen_dot = b == b'.';
                i += 1;
                while i < bytes.len() {
                    if bytes[i].is_ascii_digit() {
                        i += 1;
                    } else if bytes[i] == b'.' && !seen_dot {
                        seen_dot = true;
                        i += 1;
                    } else {
                        break;
                    }
                }
                let num = Decimal::from_str(&s[start..i]).ok()?;
                out.push(Token::Num(num));
            }
            b'a'..=b'z' | b'A'..=b'Z' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                out.push(Token::Ident(s[start..i].to_ascii_lowercase()));
            }
            _ => return None,
        }
    }
    Some(out)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn bump_node(&mut self, depth: usize) -> Option<()> {
        if depth > MAX_AST_DEPTH || self.nodes >= MAX_AST_NODES {
            return None;
        }
        self.nodes += 1;
        Some(())
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn parse_expr(&mut self, depth: usize) -> Option<Decimal> {
        self.bump_node(depth)?;
        let mut lhs = self.parse_term(depth + 1)?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Plus => {
                    self.pos += 1;
                    let rhs = self.parse_term(depth + 1)?;
                    lhs = lhs.checked_add(rhs)?;
                }
                Token::Minus => {
                    self.pos += 1;
                    let rhs = self.parse_term(depth + 1)?;
                    lhs = lhs.checked_sub(rhs)?;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_term(&mut self, depth: usize) -> Option<Decimal> {
        self.bump_node(depth)?;
        let mut lhs = self.parse_power(depth + 1)?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Star => {
                    self.pos += 1;
                    let rhs = self.parse_power(depth + 1)?;
                    lhs = lhs.checked_mul(rhs)?;
                }
                Token::Slash => {
                    self.pos += 1;
                    let rhs = self.parse_power(depth + 1)?;
                    if rhs.is_zero() {
                        return None;
                    }
                    lhs = lhs.checked_div(rhs)?;
                }
                Token::Percent => {
                    self.pos += 1;
                    let rhs = self.parse_power(depth + 1)?;
                    if rhs.is_zero() {
                        return None;
                    }
                    lhs = lhs.checked_rem(rhs)?;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_power(&mut self, depth: usize) -> Option<Decimal> {
        self.bump_node(depth)?;
        let base = self.parse_unary(depth + 1)?;
        if matches!(self.peek(), Some(Token::Caret)) {
            self.pos += 1;
            let exp = self.parse_power(depth + 1)?;
            let exp_i64 = exp.to_i64()?;
            if exp_i64.abs() > 10_000 {
                return None;
            }
            if exp.fract().is_zero() {
                return decimal_powi(base, exp_i64);
            }
            let f = base.to_f64()?.powf(exp.to_f64()?);
            if !f.is_finite() {
                return None;
            }
            return Decimal::from_f64_retain(f);
        }
        Some(base)
    }

    fn parse_unary(&mut self, depth: usize) -> Option<Decimal> {
        self.bump_node(depth)?;
        match self.peek() {
            Some(Token::Minus) => {
                self.pos += 1;
                Decimal::ZERO.checked_sub(self.parse_unary(depth + 1)?)
            }
            Some(Token::Plus) => {
                self.pos += 1;
                self.parse_unary(depth + 1)
            }
            _ => self.parse_primary(depth + 1),
        }
    }

    fn parse_primary(&mut self, depth: usize) -> Option<Decimal> {
        self.bump_node(depth)?;
        match self.peek()?.clone() {
            Token::Num(n) => {
                self.pos += 1;
                Some(n)
            }
            Token::LParen => {
                self.pos += 1;
                let v = self.parse_expr(depth + 1)?;
                if !matches!(self.peek(), Some(Token::RParen)) {
                    return None;
                }
                self.pos += 1;
                Some(v)
            }
            Token::Ident(name) => {
                self.pos += 1;
                if name == "pi" {
                    return Decimal::from_str("3.141592653589793").ok();
                }
                if name == "e" {
                    return Decimal::from_str("2.718281828459045").ok();
                }
                if !matches!(self.peek(), Some(Token::LParen)) {
                    return None;
                }
                self.pos += 1;
                let arg = self.parse_expr(depth + 1)?;
                if !matches!(self.peek(), Some(Token::RParen)) {
                    return None;
                }
                self.pos += 1;
                match name.as_str() {
                    "sqrt" => {
                        let f = arg.to_f64()?.sqrt();
                        if !f.is_finite() { return None; }
                        Decimal::from_f64_retain(f).map(|d| d.round_dp(10))
                    }
                    "abs" => Some(arg.abs()),
                    "round" => Some(arg.round()),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

fn decimal_powi(base: Decimal, exp: i64) -> Option<Decimal> {
    if exp == 0 {
        return Some(Decimal::ONE);
    }
    let neg = exp < 0;
    let mut e = exp.unsigned_abs();
    let mut acc = Decimal::ONE;
    let mut b = base;
    while e > 0 {
        if e & 1 == 1 {
            acc = acc.checked_mul(b)?;
        }
        e >>= 1;
        if e > 0 {
            b = b.checked_mul(b)?;
        }
    }
    if neg {
        Decimal::ONE.checked_div(acc)
    } else {
        Some(acc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_decimal_arithmetic() {
        let r = eval("0.1 + 0.2", SimWallTime(0)).unwrap();
        assert_eq!(r.formatted, "0.3");
    }

    #[test]
    fn unit_and_base_conversions() {
        assert_eq!(eval("0xff to dec", SimWallTime(0)).unwrap().formatted, "255");
        assert_eq!(eval("4096 to hex", SimWallTime(0)).unwrap().formatted, "0x1000");
        assert_eq!(eval("0 C to F", SimWallTime(0)).unwrap().formatted, "32 °F");
        assert_eq!(eval("512 MiB to GB", SimWallTime(0)).unwrap().formatted, "0.5369 GB");
    }

    #[test]
    fn rejects_dos_exponents_and_deep_nesting() {
        assert!(eval("2^99999999", SimWallTime(0)).is_none());
        let deep = format!("{}1{}", "(".repeat(50), ")".repeat(50));
        assert!(eval(&deep, SimWallTime(0)).is_none());
    }
}
