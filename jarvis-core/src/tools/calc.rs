//! A safe arithmetic evaluator: numbers, operators, a few functions and constants.
//! Nothing else is accepted (no names, no code).
//!
//! Precedence as in Python: `**` binds tighter than a leading minus (`-2**2` is -4) and
//! is right-associative; `//` and `%` floor like Python's.

const MAX_LENGTH: usize = 300;
const MAX_EXPONENT: f64 = 10_000.0;
const MAX_FACTORIAL: f64 = 1000.0;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Name(String),
    Op(&'static str),
    Open,
    Close,
    Comma,
}

/// Evaluate an expression the user wrote or said ("15% of 200", "٣ × ٤", "sqrt(2)").
pub fn evaluate(expression: &str) -> Result<f64, String> {
    let text = normalize(expression);
    if text.is_empty() || text.chars().count() > MAX_LENGTH {
        return Err("expression is empty or too long".into());
    }
    let tokens = tokenize(&text)?;
    let mut parser = Parser { tokens, at: 0 };
    let value = parser.expression()?;
    if parser.at != parser.tokens.len() {
        return Err(format!("unexpected {:?}", parser.tokens[parser.at]));
    }
    if value.is_finite() { Ok(value) } else { Err("the result is too large".into()) }
}

/// Western digits and ASCII operators; "%" as a percentage where it means one.
fn normalize(expression: &str) -> String {
    let mut text: String = expression
        .chars()
        .map(|c| match c {
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
            '٫' => '.',
            '×' => '*',
            '÷' => '/',
            '−' => '-',
            '،' => ',',
            '٪' => '%',
            _ => c,
        })
        .collect();
    text = text.replace('^', "**").replace("% of", "/100*").replace("%of", "/100*").replace("%)", "/100)");
    let mut text = text.trim().trim_end_matches('=').trim().to_string();
    if text.ends_with('%') {
        text.pop();
        text.push_str("/100");
    }
    text
}

fn tokenize(text: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = vec![];
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            ' ' | '\t' => i += 1,
            '0'..='9' | '.' => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                    i += 1;
                }
                // Scientific notation: 1e5, 2.5E-3.
                if i < chars.len() && matches!(chars[i], 'e' | 'E') {
                    let sign = usize::from(matches!(chars.get(i + 1), Some('+' | '-')));
                    if chars.get(i + 1 + sign).is_some_and(char::is_ascii_digit) {
                        i += 1 + sign;
                        while i < chars.len() && chars[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                }
                let number: String = chars[start..i].iter().collect();
                tokens.push(Token::Number(number.parse().map_err(|_| format!("bad number {number:?}"))?));
            }
            'a'..='z' | 'A'..='Z' => {
                let start = i;
                while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                tokens.push(Token::Name(chars[start..i].iter().collect::<String>().to_lowercase()));
            }
            '*' if next == Some('*') => { tokens.push(Token::Op("**")); i += 2; }
            '/' if next == Some('/') => { tokens.push(Token::Op("//")); i += 2; }
            '+' => { tokens.push(Token::Op("+")); i += 1; }
            '-' => { tokens.push(Token::Op("-")); i += 1; }
            '*' => { tokens.push(Token::Op("*")); i += 1; }
            '/' => { tokens.push(Token::Op("/")); i += 1; }
            '%' => { tokens.push(Token::Op("%")); i += 1; }
            '(' => { tokens.push(Token::Open); i += 1; }
            ')' => { tokens.push(Token::Close); i += 1; }
            ',' => { tokens.push(Token::Comma); i += 1; }
            other => return Err(format!("unsupported character {other:?}")),
        }
    }
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn eat(&mut self, token: &Token) -> bool {
        let found = self.peek() == Some(token);
        if found {
            self.at += 1;
        }
        found
    }

    fn operator(&mut self, choices: &[&str]) -> Option<&'static str> {
        match self.peek() {
            Some(Token::Op(op)) if choices.contains(op) => {
                let op = *op;
                self.at += 1;
                Some(op)
            }
            _ => None,
        }
    }

    /// sum := product (("+" | "-") product)*
    fn expression(&mut self) -> Result<f64, String> {
        let mut value = self.product()?;
        while let Some(op) = self.operator(&["+", "-"]) {
            let right = self.product()?;
            value = if op == "+" { value + right } else { value - right };
        }
        Ok(value)
    }

    /// product := unary (("*" | "/" | "//" | "%") unary)*
    fn product(&mut self) -> Result<f64, String> {
        let mut value = self.unary()?;
        while let Some(op) = self.operator(&["*", "/", "//", "%"]) {
            let right = self.unary()?;
            if op != "*" && right == 0.0 {
                return Err("division by zero".into());
            }
            value = match op {
                "*" => value * right,
                "/" => value / right,
                "//" => (value / right).floor(),
                _ => value - right * (value / right).floor(),
            };
        }
        Ok(value)
    }

    /// unary := ("+" | "-") unary | power
    fn unary(&mut self) -> Result<f64, String> {
        match self.operator(&["+", "-"]) {
            Some("-") => Ok(-self.unary()?),
            Some(_) => self.unary(),
            None => self.power(),
        }
    }

    /// power := atom ("**" unary)?
    fn power(&mut self) -> Result<f64, String> {
        let base = self.atom()?;
        if self.operator(&["**"]).is_none() {
            return Ok(base);
        }
        let exponent = self.unary()?;
        if exponent.abs() > MAX_EXPONENT {
            return Err("exponent too large".into());
        }
        Ok(base.powf(exponent))
    }

    /// atom := number | constant | function "(" arguments ")" | "(" sum ")"
    fn atom(&mut self) -> Result<f64, String> {
        match self.tokens.get(self.at).cloned() {
            Some(Token::Number(n)) => {
                self.at += 1;
                Ok(n)
            }
            Some(Token::Open) => {
                self.at += 1;
                let value = self.expression()?;
                if !self.eat(&Token::Close) {
                    return Err("missing )".into());
                }
                Ok(value)
            }
            Some(Token::Name(name)) => {
                self.at += 1;
                if self.eat(&Token::Open) {
                    let arguments = self.arguments()?;
                    call(&name, &arguments)
                } else {
                    constant(&name)
                }
            }
            Some(other) => Err(format!("unexpected {other:?}")),
            None => Err("the expression ends too soon".into()),
        }
    }

    fn arguments(&mut self) -> Result<Vec<f64>, String> {
        let mut arguments = vec![];
        if self.eat(&Token::Close) {
            return Ok(arguments);
        }
        loop {
            arguments.push(self.expression()?);
            if self.eat(&Token::Close) {
                return Ok(arguments);
            }
            if !self.eat(&Token::Comma) {
                return Err("expected , or )".into());
            }
        }
    }
}

fn constant(name: &str) -> Result<f64, String> {
    match name {
        "pi" => Ok(std::f64::consts::PI),
        "e" => Ok(std::f64::consts::E),
        "tau" => Ok(std::f64::consts::TAU),
        _ => Err(format!("unknown name {name:?}")),
    }
}

/// The functions; angles are in degrees.
fn call(name: &str, args: &[f64]) -> Result<f64, String> {
    let one = || match args {
        [x] => Ok(*x),
        _ => Err(format!("{name} takes one number")),
    };
    let value = match name {
        "sqrt" => one()?.sqrt(),
        "cbrt" => one()?.cbrt(),
        "abs" => one()?.abs(),
        "floor" => one()?.floor(),
        "ceil" => one()?.ceil(),
        "exp" => one()?.exp(),
        "log10" => one()?.log10(),
        "log2" => one()?.log2(),
        "log" => match args {
            [x] => x.ln(),
            [x, base] => x.log(*base),
            _ => return Err("log takes a number and an optional base".into()),
        },
        "round" => match args {
            [x] => round_half_even(*x),
            [x, digits] => {
                let scale = 10f64.powi(*digits as i32);
                round_half_even(x * scale) / scale
            }
            _ => return Err("round takes a number and optional digits".into()),
        },
        "sin" => one()?.to_radians().sin(),
        "cos" => one()?.to_radians().cos(),
        "tan" => one()?.to_radians().tan(),
        "asin" => one()?.asin().to_degrees(),
        "acos" => one()?.acos().to_degrees(),
        "atan" => one()?.atan().to_degrees(),
        "factorial" => factorial(one()?)?,
        "min" | "max" if args.is_empty() => return Err(format!("{name} needs numbers")),
        "min" => args.iter().copied().fold(f64::INFINITY, f64::min),
        "max" => args.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        _ => return Err(format!("unknown function {name:?}")),
    };
    if value.is_nan() { Err(format!("{name} is not defined there")) } else { Ok(value) }
}

/// Python's round(): halves go to the even neighbour.
fn round_half_even(x: f64) -> f64 {
    let rounded = x.round();
    if (x - x.trunc()).abs() == 0.5 { 2.0 * (x / 2.0).round() } else { rounded }
}

fn factorial(n: f64) -> Result<f64, String> {
    if n < 0.0 || n.fract() != 0.0 {
        return Err("factorial needs a whole number ≥ 0".into());
    }
    if n > MAX_FACTORIAL {
        return Err("factorial argument too large".into());
    }
    Ok((1..=n as u64).map(|k| k as f64).product())
}

/// Whole numbers without ".0"; others with up to 10 significant digits.
pub fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        return format!("{}", value as i64);
    }
    let magnitude = if value == 0.0 { 0 } else { value.abs().log10().floor() as i32 };
    if !(-5..15).contains(&magnitude) {
        let text = format!("{value:.9e}");
        let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
        return format!("{}e{exponent}", trim_zeros(mantissa));
    }
    let decimals = (9 - magnitude).max(0) as usize;
    trim_zeros(&format!("{value:.decimals$}")).to_string()
}

fn trim_zeros(text: &str) -> &str {
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calc(expression: &str) -> String {
        evaluate(expression).map(format_number).unwrap_or_else(|e| format!("error: {e}"))
    }

    #[test]
    fn arithmetic_like_python() {
        assert_eq!(calc("(3+4)*2"), "14");
        assert_eq!(calc("-2**2"), "-4");
        assert_eq!(calc("2**3**2"), "512");
        assert_eq!(calc("2^10"), "1024");
        assert_eq!(calc("7 // 2"), "3");
        assert_eq!(calc("-7 // 2"), "-4");
        assert_eq!(calc("-7 % 3"), "2");
        assert_eq!(calc("1/3"), "0.3333333333");
        assert_eq!(calc("1e3 + 1"), "1001");
    }

    #[test]
    fn spoken_forms_and_functions() {
        assert_eq!(calc("15% of 200"), "30");
        assert_eq!(calc("15%"), "0.15");
        assert_eq!(calc("٣ × ٤ ="), "12");
        assert_eq!(calc("sqrt(16) + factorial(5)"), "124");
        assert_eq!(calc("sin(30)"), "0.5");
        assert_eq!(calc("max(1, 9, 4)"), "9");
        assert_eq!(calc("round(2.5)"), "2");
        assert_eq!(calc("log(8, 2)"), "3");
        assert_eq!(calc("pi"), "3.141592654");
    }

    #[test]
    fn refusals() {
        assert!(calc("1/0").contains("division by zero"));
        assert!(calc("2**100000").contains("exponent too large"));
        assert!(calc("factorial(5000)").contains("too large"));
        assert!(calc("__import__('os')").starts_with("error"));
        assert!(calc("x + 1").starts_with("error"));
        assert!(calc("(1 + 2").starts_with("error"));
        assert!(calc("").starts_with("error"));
    }
}
