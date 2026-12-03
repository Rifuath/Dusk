//! Launcher calculator: type `12*7`, `(3+4)^2/7`, `sqrt(2)`, `15% of 80` or `5 km to mi` and the
//! answer shows as the first row; Enter copies it.

/// The answer for `q`, or None if `q` isn't a calculation (plain words, a lone number…).
pub fn answer(q: &str) -> Option<String> {
    let q = q.trim();
    if q.is_empty() {
        return None;
    }
    if let Some(a) = convert(q) {
        return Some(a);
    }
    // "15% of 80"
    let lower = q.to_lowercase();
    if let Some((a, b)) = lower.split_once("% of ") {
        let (a, b) = (eval(a)?, eval(b)?);
        return Some(fmt(a / 100.0 * b));
    }
    // only things that look like maths: an operator or a function, not just a number
    let mathy = q.chars().any(|c| "+-*/^%()".contains(c)) || ["sqrt", "sin", "cos", "tan", "ln", "log", "abs", "pi"].iter().any(|f| lower.contains(f));
    if !mathy || q.parse::<f64>().is_ok() {
        return None;
    }
    let v = eval(q)?;
    v.is_finite().then(|| fmt(v))
}

fn fmt(v: f64) -> String {
    if v.fract().abs() < 1e-9 && v.abs() < 1e15 {
        return format!("{}", v.round() as i64);
    }
    let s = format!("{:.10}", v);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

// ---------------------------------------------------------------- expressions

pub fn eval(s: &str) -> Option<f64> {
    let toks = lex(s)?;
    let mut p = Parser { t: &toks, i: 0 };
    let v = p.expr()?;
    (p.i == toks.len()).then_some(v)
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Op(char),
}

fn lex(s: &str) -> Option<Vec<Tok>> {
    let c: Vec<char> = s.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() || ch == ',' || ch == '_' {
            i += 1;
        } else if ch.is_ascii_digit() || ch == '.' {
            let st = i;
            while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.' || c[i] == '_' || c[i] == ',') {
                i += 1;
            }
            // scientific notation: 1e5, 2.5e-3
            if i + 1 < c.len() && (c[i] == 'e' || c[i] == 'E') && (c[i + 1].is_ascii_digit() || ((c[i + 1] == '-' || c[i + 1] == '+') && i + 2 < c.len() && c[i + 2].is_ascii_digit())) {
                i += 2;
                while i < c.len() && c[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let n: String = c[st..i].iter().filter(|&&x| x != '_' && x != ',').collect();
            out.push(Tok::Num(n.parse().ok()?));
        } else if ch.is_alphabetic() {
            let st = i;
            while i < c.len() && c[i].is_alphanumeric() {
                i += 1;
            }
            out.push(Tok::Ident(c[st..i].iter().collect::<String>().to_lowercase()));
        } else if "+-*/^%()x×÷".contains(ch) {
            out.push(Tok::Op(match ch {
                'x' | '×' => '*',
                '÷' => '/',
                o => o,
            }));
            i += 1;
        } else {
            return None;
        }
    }
    Some(out)
}

struct Parser<'a> {
    t: &'a [Tok],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }
    fn eat(&mut self, op: char) -> bool {
        if self.peek() == Some(&Tok::Op(op)) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    // expr := term (('+'|'-') term)*
    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        loop {
            if self.eat('+') {
                v += self.term()?;
            } else if self.eat('-') {
                v -= self.term()?;
            } else {
                return Some(v);
            }
        }
    }
    // term := power (('*'|'/'|'%') power | implicit-multiply)*
    fn term(&mut self) -> Option<f64> {
        let mut v = self.power()?;
        loop {
            if self.eat('*') {
                v *= self.power()?;
            } else if self.eat('/') {
                v /= self.power()?;
            } else if self.eat('%') {
                v %= self.power()?;
            } else if matches!(self.peek(), Some(Tok::Op('(')) | Some(Tok::Ident(_))) {
                v *= self.power()?; // 2(3+4), 2pi
            } else {
                return Some(v);
            }
        }
    }
    // power := unary ('^' power)?
    fn power(&mut self) -> Option<f64> {
        let b = self.unary()?;
        if self.eat('^') {
            return Some(b.powf(self.power()?));
        }
        Some(b)
    }
    fn unary(&mut self) -> Option<f64> {
        if self.eat('-') {
            return Some(-self.unary()?);
        }
        if self.eat('+') {
            return self.unary();
        }
        self.atom()
    }
    fn atom(&mut self) -> Option<f64> {
        match self.peek()?.clone() {
            Tok::Num(n) => {
                self.i += 1;
                Some(n)
            }
            Tok::Op('(') => {
                self.i += 1;
                let v = self.expr()?;
                self.eat(')'); // forgive a missing ')'
                Some(v)
            }
            Tok::Ident(name) => {
                self.i += 1;
                match name.as_str() {
                    "pi" => Some(std::f64::consts::PI),
                    "e" => Some(std::f64::consts::E),
                    f => {
                        let a = self.power()?;
                        Some(match f {
                            "sqrt" => a.sqrt(),
                            "sin" => a.to_radians().sin(),
                            "cos" => a.to_radians().cos(),
                            "tan" => a.to_radians().tan(),
                            "ln" => a.ln(),
                            "log" => a.log10(),
                            "abs" => a.abs(),
                            _ => return None,
                        })
                    }
                }
            }
            Tok::Op(_) => None,
        }
    }
}

// ---------------------------------------------------------------- units

#[derive(PartialEq, Clone, Copy)]
enum Dim {
    Len,
    Mass,
    Data,
    Time,
    Temp,
}

/// (names, dimension, size in the base unit: m, kg, byte, second)
const UNITS: &[(&[&str], Dim, f64)] = &[
    (&["mm"], Dim::Len, 0.001),
    (&["cm"], Dim::Len, 0.01),
    (&["m", "meter", "meters", "metre", "metres"], Dim::Len, 1.0),
    (&["km"], Dim::Len, 1000.0),
    (&["in", "inch", "inches"], Dim::Len, 0.0254),
    (&["ft", "foot", "feet"], Dim::Len, 0.3048),
    (&["yd", "yard", "yards"], Dim::Len, 0.9144),
    (&["mi", "mile", "miles"], Dim::Len, 1609.344),
    (&["g", "gram", "grams"], Dim::Mass, 0.001),
    (&["kg", "kilo", "kilos"], Dim::Mass, 1.0),
    (&["lb", "lbs", "pound", "pounds"], Dim::Mass, 0.453_592_37),
    (&["oz", "ounce", "ounces"], Dim::Mass, 0.028_349_523_125),
    (&["b", "byte", "bytes"], Dim::Data, 1.0),
    (&["kb"], Dim::Data, 1e3),
    (&["mb"], Dim::Data, 1e6),
    (&["gb"], Dim::Data, 1e9),
    (&["tb"], Dim::Data, 1e12),
    (&["kib"], Dim::Data, 1024.0),
    (&["mib"], Dim::Data, 1_048_576.0),
    (&["gib"], Dim::Data, 1_073_741_824.0),
    (&["s", "sec", "secs", "second", "seconds"], Dim::Time, 1.0),
    (&["min", "mins", "minute", "minutes"], Dim::Time, 60.0),
    (&["h", "hr", "hrs", "hour", "hours"], Dim::Time, 3600.0),
    (&["day", "days"], Dim::Time, 86400.0),
    (&["c", "°c", "celsius"], Dim::Temp, 0.0),
    (&["f", "°f", "fahrenheit"], Dim::Temp, 1.0),
    (&["k", "kelvin"], Dim::Temp, 2.0),
];

fn unit(s: &str) -> Option<(Dim, f64, &'static str)> {
    let s = s.trim().to_lowercase();
    UNITS.iter().find(|(names, _, _)| names.contains(&s.as_str())).map(|(n, d, f)| (*d, *f, n[0]))
}

/// "5 km to mi", "100f in c", "3.5 gib to mb"
fn convert(q: &str) -> Option<String> {
    let lower = q.to_lowercase();
    let (lhs, to) = lower.split_once(" to ").or_else(|| lower.split_once(" in "))?;
    let lhs = lhs.trim();
    let split = lhs.find(|c: char| c.is_alphabetic() || c == '°')?;
    let (num, from) = lhs.split_at(split);
    let v = eval(num)?;
    let (d1, f1, _) = unit(from)?;
    let (d2, f2, name) = unit(to)?;
    if d1 != d2 {
        return None;
    }
    let out = if d1 == Dim::Temp {
        let c = match f1 as u8 {
            0 => v,
            1 => (v - 32.0) * 5.0 / 9.0,
            _ => v - 273.15,
        };
        match f2 as u8 {
            0 => c,
            1 => c * 9.0 / 5.0 + 32.0,
            _ => c + 273.15,
        }
    } else {
        v * f1 / f2
    };
    let name = match name {
        "c" => "°C",
        "f" => "°F",
        "k" => "K",
        n => n,
    };
    Some(format!("{} {name}", fmt(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maths() {
        assert_eq!(answer("12*7").as_deref(), Some("84"));
        assert_eq!(answer("(3+4)^2/7").as_deref(), Some("7"));
        assert_eq!(answer("2^3^2").as_deref(), Some("512"));
        assert_eq!(answer("-3 + 10").as_deref(), Some("7"));
        assert_eq!(answer("1/3").as_deref(), Some("0.3333333333"));
        assert_eq!(answer("2pi").as_deref(), Some("6.2831853072"));
        assert_eq!(answer("sqrt(16)+1").as_deref(), Some("5"));
        assert_eq!(answer("15% of 80").as_deref(), Some("12"));
        assert_eq!(answer("1,000 * 3").as_deref(), Some("3000"));
    }

    #[test]
    fn not_maths() {
        assert_eq!(answer("firefox"), None);
        assert_eq!(answer("42"), None);
        assert_eq!(answer("kitty -e nvim"), None);
        assert_eq!(answer("1/0"), None);
    }

    #[test]
    fn units() {
        assert_eq!(answer("5 km to mi").as_deref(), Some("3.1068559612 mi"));
        assert_eq!(answer("100f in c").as_deref(), Some("37.7777777778 °C"));
        assert_eq!(answer("1 gib to mb").as_deref(), Some("1073.741824 mb"));
        assert_eq!(answer("2 h to min").as_deref(), Some("120 min"));
        assert_eq!(answer("5 km to kg"), None);
    }
}
