//! Small expression language for custom columns, inspired by Power Query M.
//!
//! Supported:
//! - Column references: `[Ventas]`, `[Precio Unitario]`
//! - Literals: `12`, `3.5`, `"texto"`, `true`, `false`, `null`
//! - Operators: `+ - * /`, `&` (concatenate), `= <> < <= > >=`, `and`, `or`, `not`
//! - Conditionals: `if [Ventas] > 100 then "Alta" else "Baja"`
//! - Functions: Text.Upper, Text.Lower, Text.Trim, Text.Length, Text.Start, Text.End,
//!   Text.Contains, Text.From, Number.From, Number.Round, Number.Abs,
//!   Date.Year, Date.Month, Date.Day

use super::value::{DataType, Value};
use chrono::Datelike;
use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Num(f64, bool),
    Str(String),
    Col(String),
    Ident(String),
    Op(&'static str),
}

#[derive(Debug, Clone)]
pub enum Expr {
    Lit(Value),
    Col(String),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

#[derive(Debug, Clone, Copy)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

fn tokenize(src: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            let n = s.parse::<f64>().map_err(|_| format!("Número no válido: {s}"))?;
            out.push(Token::Num(n, !s.contains('.')));
        } else if c == '"' {
            i += 1;
            let mut s = String::new();
            loop {
                match chars.get(i) {
                    None => return Err("Falta cerrar la comilla \"".to_string()),
                    Some('"') if chars.get(i + 1) == Some(&'"') => {
                        s.push('"');
                        i += 2;
                    }
                    Some('"') => {
                        i += 1;
                        break;
                    }
                    Some(ch) => {
                        s.push(*ch);
                        i += 1;
                    }
                }
            }
            out.push(Token::Str(s));
        } else if c == '[' {
            let end = chars[i..]
                .iter()
                .position(|&ch| ch == ']')
                .ok_or("Falta cerrar el corchete ]")?;
            out.push(Token::Col(chars[i + 1..i + end].iter().collect()));
            i += end + 1;
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.') {
                i += 1;
            }
            out.push(Token::Ident(chars[start..i].iter().collect()));
        } else {
            let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
            let op = match two.as_str() {
                "<>" => Some("<>"),
                "<=" => Some("<="),
                ">=" => Some(">="),
                _ => None,
            };
            if let Some(op) = op {
                out.push(Token::Op(op));
                i += 2;
                continue;
            }
            let op = match c {
                '+' => "+",
                '-' => "-",
                '*' => "*",
                '/' => "/",
                '&' => "&",
                '=' => "=",
                '<' => "<",
                '>' => ">",
                '(' => "(",
                ')' => ")",
                ',' => ",",
                other => return Err(format!("Carácter inesperado: '{other}'")),
            };
            out.push(Token::Op(op));
            i += 1;
        }
    }
    Ok(out)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.pos).cloned();
        self.pos += 1;
        t
    }

    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Token::Op(o)) if *o == op)
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Some(Token::Ident(s)) if s.eq_ignore_ascii_case(kw))
    }

    fn expect_op(&mut self, op: &str) -> Result<(), String> {
        if self.is_op(op) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("Se esperaba '{op}'"))
        }
    }

    fn expect_kw(&mut self, kw: &str) -> Result<(), String> {
        if self.is_kw(kw) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("Se esperaba '{kw}'"))
        }
    }

    fn expr(&mut self) -> Result<Expr, String> {
        if self.is_kw("if") {
            self.pos += 1;
            let cond = self.expr()?;
            self.expect_kw("then")?;
            let a = self.expr()?;
            self.expect_kw("else")?;
            let b = self.expr()?;
            return Ok(Expr::If(Box::new(cond), Box::new(a), Box::new(b)));
        }
        self.or()
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut left = self.and()?;
        while self.is_kw("or") {
            self.pos += 1;
            let right = self.and()?;
            left = Expr::Bin(BinOp::Or, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut left = self.not()?;
        while self.is_kw("and") {
            self.pos += 1;
            let right = self.not()?;
            left = Expr::Bin(BinOp::And, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn not(&mut self) -> Result<Expr, String> {
        if self.is_kw("not") {
            self.pos += 1;
            return Ok(Expr::Not(Box::new(self.not()?)));
        }
        self.cmp()
    }

    fn cmp(&mut self) -> Result<Expr, String> {
        let left = self.add()?;
        let op = match self.peek() {
            Some(Token::Op("=")) => BinOp::Eq,
            Some(Token::Op("<>")) => BinOp::Ne,
            Some(Token::Op("<")) => BinOp::Lt,
            Some(Token::Op("<=")) => BinOp::Le,
            Some(Token::Op(">")) => BinOp::Gt,
            Some(Token::Op(">=")) => BinOp::Ge,
            _ => return Ok(left),
        };
        self.pos += 1;
        let right = self.add()?;
        Ok(Expr::Bin(op, Box::new(left), Box::new(right)))
    }

    fn add(&mut self) -> Result<Expr, String> {
        let mut left = self.mul()?;
        loop {
            let op = match self.peek() {
                Some(Token::Op("+")) => BinOp::Add,
                Some(Token::Op("-")) => BinOp::Sub,
                Some(Token::Op("&")) => BinOp::Concat,
                _ => return Ok(left),
            };
            self.pos += 1;
            let right = self.mul()?;
            left = Expr::Bin(op, Box::new(left), Box::new(right));
        }
    }

    fn mul(&mut self) -> Result<Expr, String> {
        let mut left = self.unary()?;
        loop {
            let op = match self.peek() {
                Some(Token::Op("*")) => BinOp::Mul,
                Some(Token::Op("/")) => BinOp::Div,
                _ => return Ok(left),
            };
            self.pos += 1;
            let right = self.unary()?;
            left = Expr::Bin(op, Box::new(left), Box::new(right));
        }
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.is_op("-") {
            self.pos += 1;
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr, String> {
        match self.next() {
            Some(Token::Num(n, is_int)) => Ok(Expr::Lit(if is_int && n.abs() < 9.0e15 {
                Value::Int(n as i64)
            } else {
                Value::Float(n)
            })),
            Some(Token::Str(s)) => Ok(Expr::Lit(Value::text(s))),
            Some(Token::Col(c)) => Ok(Expr::Col(c)),
            Some(Token::Op("(")) => {
                let e = self.expr()?;
                self.expect_op(")")?;
                Ok(e)
            }
            Some(Token::Ident(id)) => match id.to_lowercase().as_str() {
                "null" => Ok(Expr::Lit(Value::Null)),
                "true" => Ok(Expr::Lit(Value::Bool(true))),
                "false" => Ok(Expr::Lit(Value::Bool(false))),
                "if" => {
                    self.pos -= 1;
                    self.expr()
                }
                _ => {
                    self.expect_op("(")?;
                    let mut args = Vec::new();
                    if !self.is_op(")") {
                        loop {
                            args.push(self.expr()?);
                            if self.is_op(",") {
                                self.pos += 1;
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect_op(")")?;
                    check_function(&id, args.len())?;
                    Ok(Expr::Call(id, args))
                }
            },
            Some(Token::Op(op)) => Err(format!("Operador inesperado '{op}'")),
            None => Err("La expresión está incompleta".to_string()),
        }
    }
}

const FUNCTIONS: &[(&str, usize, usize)] = &[
    ("text.upper", 1, 1),
    ("text.lower", 1, 1),
    ("text.trim", 1, 1),
    ("text.length", 1, 1),
    ("text.start", 2, 2),
    ("text.end", 2, 2),
    ("text.contains", 2, 2),
    ("text.from", 1, 1),
    ("number.from", 1, 1),
    ("number.round", 1, 2),
    ("number.abs", 1, 1),
    ("date.year", 1, 1),
    ("date.month", 1, 1),
    ("date.day", 1, 1),
];

pub fn function_names() -> Vec<&'static str> {
    vec![
        "Text.Upper(x)",
        "Text.Lower(x)",
        "Text.Trim(x)",
        "Text.Length(x)",
        "Text.Start(x, n)",
        "Text.End(x, n)",
        "Text.Contains(x, \"a\")",
        "Text.From(x)",
        "Number.From(x)",
        "Number.Round(x, 2)",
        "Number.Abs(x)",
        "Date.Year(x)",
        "Date.Month(x)",
        "Date.Day(x)",
    ]
}

fn check_function(name: &str, argc: usize) -> Result<(), String> {
    let lower = name.to_lowercase();
    match FUNCTIONS.iter().find(|(n, _, _)| *n == lower) {
        None => Err(format!("Función desconocida: {name}")),
        Some((_, min, max)) if argc < *min || argc > *max => {
            Err(format!("{name} recibe {min}..{max} argumentos, se pasaron {argc}"))
        }
        Some(_) => Ok(()),
    }
}

pub fn parse(src: &str) -> Result<Expr, String> {
    let tokens = tokenize(src)?;
    if tokens.is_empty() {
        return Err("La expresión está vacía".to_string());
    }
    let mut p = Parser { tokens, pos: 0 };
    let e = p.expr()?;
    if p.pos < p.tokens.len() {
        return Err(format!("Texto inesperado después de la posición {}", p.pos));
    }
    Ok(e)
}

impl Expr {
    pub fn columns(&self, out: &mut Vec<String>) {
        match self {
            Expr::Lit(_) => {}
            Expr::Col(c) => {
                if !out.contains(c) {
                    out.push(c.clone())
                }
            }
            Expr::Neg(e) | Expr::Not(e) => e.columns(out),
            Expr::Bin(_, a, b) => {
                a.columns(out);
                b.columns(out);
            }
            Expr::If(a, b, c) => {
                a.columns(out);
                b.columns(out);
                c.columns(out);
            }
            Expr::Call(_, args) => args.iter().for_each(|a| a.columns(out)),
        }
    }

    /// Evaluates the expression against a row. `get` returns a column value by name.
    pub fn eval(&self, get: &dyn Fn(&str) -> Value) -> Result<Value, String> {
        match self {
            Expr::Lit(v) => Ok(v.clone()),
            Expr::Col(c) => Ok(get(c)),
            Expr::Neg(e) => match e.eval(get)? {
                Value::Null => Ok(Value::Null),
                Value::Int(i) => Ok(Value::Int(-i)),
                Value::Float(f) => Ok(Value::Float(-f)),
                other => Err(format!("No se puede negar \"{}\"", other.display())),
            },
            Expr::Not(e) => match e.eval(get)? {
                Value::Null => Ok(Value::Null),
                Value::Bool(b) => Ok(Value::Bool(!b)),
                other => Err(format!("'not' requiere un valor lógico, se obtuvo \"{}\"", other.display())),
            },
            Expr::If(c, a, b) => match c.eval(get)? {
                Value::Bool(true) => a.eval(get),
                Value::Bool(false) | Value::Null => b.eval(get),
                other => Err(format!("La condición debe ser lógica, se obtuvo \"{}\"", other.display())),
            },
            Expr::Bin(op, a, b) => {
                let a = a.eval(get)?;
                let b = b.eval(get)?;
                binary(*op, a, b)
            }
            Expr::Call(name, args) => {
                let vals = args.iter().map(|a| a.eval(get)).collect::<Result<Vec<_>, _>>()?;
                call(name, vals)
            }
        }
    }
}

fn as_bool(v: &Value) -> Result<Option<bool>, String> {
    match v {
        Value::Null => Ok(None),
        Value::Bool(b) => Ok(Some(*b)),
        other => Err(format!("Se esperaba un valor lógico, se obtuvo \"{}\"", other.display())),
    }
}

fn binary(op: BinOp, a: Value, b: Value) -> Result<Value, String> {
    if let Value::Error(e) = &a {
        return Err(e.to_string());
    }
    if let Value::Error(e) = &b {
        return Err(e.to_string());
    }
    match op {
        BinOp::And | BinOp::Or => {
            let (x, y) = (as_bool(&a)?, as_bool(&b)?);
            Ok(match (op, x, y) {
                (BinOp::And, Some(false), _) | (BinOp::And, _, Some(false)) => Value::Bool(false),
                (BinOp::Or, Some(true), _) | (BinOp::Or, _, Some(true)) => Value::Bool(true),
                (_, Some(x), Some(y)) => Value::Bool(if matches!(op, BinOp::And) { x && y } else { x || y }),
                _ => Value::Null,
            })
        }
        BinOp::Concat => Ok(Value::text(format!("{}{}", a.as_text(), b.as_text()))),
        BinOp::Eq => Ok(Value::Bool(a.compare(&b) == Ordering::Equal)),
        BinOp::Ne => Ok(Value::Bool(a.compare(&b) != Ordering::Equal)),
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            if a.is_null() || b.is_null() {
                return Ok(Value::Null);
            }
            let ord = a.compare(&b);
            Ok(Value::Bool(match op {
                BinOp::Lt => ord == Ordering::Less,
                BinOp::Le => ord != Ordering::Greater,
                BinOp::Gt => ord == Ordering::Greater,
                _ => ord != Ordering::Less,
            }))
        }
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
            if a.is_null() || b.is_null() {
                return Ok(Value::Null);
            }
            if let (Value::Int(x), Value::Int(y)) = (&a, &b) {
                let r = match op {
                    BinOp::Add => x.checked_add(*y),
                    BinOp::Sub => x.checked_sub(*y),
                    BinOp::Mul => x.checked_mul(*y),
                    _ => None,
                };
                if let Some(r) = r {
                    return Ok(Value::Int(r));
                }
            }
            let (Some(x), Some(y)) = (num(&a), num(&b)) else {
                let hint = if matches!(op, BinOp::Add) { " (use & para unir textos)" } else { "" };
                return Err(format!(
                    "No se puede operar \"{}\" con \"{}\"{hint}",
                    a.display(),
                    b.display()
                ));
            };
            match op {
                BinOp::Add => Ok(Value::Float(x + y)),
                BinOp::Sub => Ok(Value::Float(x - y)),
                BinOp::Mul => Ok(Value::Float(x * y)),
                _ if y == 0.0 => Err("División por cero".to_string()),
                _ => Ok(Value::Float(x / y)),
            }
        }
    }
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
}

fn call(name: &str, args: Vec<Value>) -> Result<Value, String> {
    let lower = name.to_lowercase();
    let a = &args[0];
    if a.is_null() && lower != "text.from" {
        return Ok(Value::Null);
    }
    let int_arg = |i: usize| -> Result<usize, String> {
        args.get(i)
            .and_then(|v| v.as_f64())
            .map(|f| f.max(0.0) as usize)
            .ok_or_else(|| format!("{name}: el argumento {} debe ser numérico", i + 1))
    };
    let date_of = |v: &Value| match v.convert(DataType::Date) {
        Value::Date(d) => Ok(d),
        _ => Err(format!("{name}: \"{}\" no es una fecha", v.display())),
    };
    Ok(match lower.as_str() {
        "text.upper" => Value::text(a.as_text().to_uppercase()),
        "text.lower" => Value::text(a.as_text().to_lowercase()),
        "text.trim" => Value::text(a.as_text().trim()),
        "text.length" => Value::Int(a.as_text().chars().count() as i64),
        "text.start" => Value::text(a.as_text().chars().take(int_arg(1)?).collect::<String>()),
        "text.end" => {
            let s: Vec<char> = a.as_text().chars().collect();
            let n = int_arg(1)?.min(s.len());
            Value::text(s[s.len() - n..].iter().collect::<String>())
        }
        "text.contains" => Value::Bool(a.as_text().contains(&args[1].as_text())),
        "text.from" => {
            if a.is_null() {
                Value::Null
            } else {
                Value::text(a.as_text())
            }
        }
        "number.from" => match a.convert(DataType::Decimal) {
            Value::Error(e) => return Err(e.to_string()),
            v => v,
        },
        "number.round" => {
            let x = a.as_f64().ok_or_else(|| format!("{name}: \"{}\" no es numérico", a.display()))?;
            let digits = if args.len() > 1 { int_arg(1)? as i32 } else { 0 };
            let factor = 10f64.powi(digits);
            let r = (x * factor).round() / factor;
            if digits == 0 {
                Value::Int(r as i64)
            } else {
                Value::Float(r)
            }
        }
        "number.abs" => match a {
            Value::Int(i) => Value::Int(i.abs()),
            other => Value::Float(
                other
                    .as_f64()
                    .ok_or_else(|| format!("{name}: \"{}\" no es numérico", other.display()))?
                    .abs(),
            ),
        },
        "date.year" => Value::Int(date_of(a)?.year() as i64),
        "date.month" => Value::Int(date_of(a)?.month() as i64),
        "date.day" => Value::Int(date_of(a)?.day() as i64),
        _ => return Err(format!("Función desconocida: {name}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_with(src: &str, cols: &[(&str, Value)]) -> Result<Value, String> {
        let e = parse(src)?;
        e.eval(&|name: &str| {
            cols.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.clone())
                .unwrap_or(Value::Null)
        })
    }

    #[test]
    fn arithmetic_and_columns() {
        let cols = [("Precio", Value::Float(2.5)), ("Cantidad", Value::Int(4))];
        assert_eq!(eval_with("[Precio] * [Cantidad]", &cols), Ok(Value::Float(10.0)));
        assert_eq!(eval_with("1 + 2 * 3", &[]), Ok(Value::Int(7)));
        assert_eq!(eval_with("(1 + 2) * 3", &[]), Ok(Value::Int(9)));
    }

    #[test]
    fn conditionals_and_text() {
        let cols = [("Ventas", Value::Int(150)), ("Nombre", Value::text(" ana "))];
        assert_eq!(
            eval_with("if [Ventas] > 100 then \"Alta\" else \"Baja\"", &cols),
            Ok(Value::text("Alta"))
        );
        assert_eq!(
            eval_with("Text.Upper(Text.Trim([Nombre])) & \"!\"", &cols),
            Ok(Value::text("ANA!"))
        );
        assert!(eval_with("Foo(1)", &[]).is_err());
        assert!(eval_with("1 / 0", &[]).is_err());
    }
}
