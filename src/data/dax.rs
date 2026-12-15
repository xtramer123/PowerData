//! DAX (Data Analysis Expressions) parser and evaluator for:
//! - Measures (SUM, AVERAGE, COUNT, DISTINCTCOUNT, COUNTROWS, CALCULATE, DIVIDE, IF, ...)
//! - Calculated Columns (Table[Col], IF, SWITCH, UPPER/LOWER/LEFT/RIGHT, YEAR/MONTH/DAY, ...)
//! - Calculated Tables (CALENDAR, SUMMARIZE, VALUES/DISTINCT)

use super::table::{Column, Relationship, Table};
use super::value::{DataType, HashKey, Value};
use chrono::{Datelike, Local, NaiveDate};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone)]
pub struct Measure {
    pub table: String,
    pub name: String,
    pub expression: String,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64, bool),
    Str(String),
    TableCol(String, String),
    Bracket(String),
    Ident(String),
    Op(&'static str),
}

#[derive(Debug, Clone)]
pub enum DaxExpr {
    Lit(Value),
    TableCol(String, String),
    Bracket(String),
    Ident(String),
    Neg(Box<DaxExpr>),
    #[allow(dead_code)]
    Not(Box<DaxExpr>),
    Bin(DaxOp, Box<DaxExpr>, Box<DaxExpr>),
    Call(String, Vec<DaxExpr>),
}

#[derive(Debug, Clone, Copy)]
pub enum DaxOp {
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

/// Splits `Name = <expr>` into `(Name, <expr>)`.
pub fn split_assignment(input: &str) -> Result<(String, String), String> {
    let trimmed = input.trim();
    let eq = trimmed
        .find('=')
        .ok_or("La fórmula DAX debe tener el formato: Nombre = Expresión")?;
    let name = trimmed[..eq].trim().trim_matches('\'').to_string();
    let expr = trimmed[eq + 1..].trim().to_string();
    if name.is_empty() {
        return Err("El nombre antes del '=' no puede estar vacío.".into());
    }
    if expr.is_empty() {
        return Err("La expresión después del '=' no puede estar vacía.".into());
    }
    Ok((name, expr))
}

fn tokenize(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit()
            || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            let n = s
                .parse::<f64>()
                .map_err(|_| format!("Número DAX inválido: {s}"))?;
            out.push(Tok::Num(n, !s.contains('.')));
        } else if c == '"' {
            i += 1;
            let mut s = String::new();
            loop {
                match chars.get(i) {
                    None => return Err("Falta cerrar comillas \"".into()),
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
            out.push(Tok::Str(s));
        } else if c == '\'' {
            // Quoted table name followed by [Column]
            i += 1;
            let mut tname = String::new();
            while i < chars.len() && chars[i] != '\'' {
                tname.push(chars[i]);
                i += 1;
            }
            if chars.get(i) != Some(&'\'') {
                return Err("Falta cerrar comilla simple '".into());
            }
            i += 1;
            if chars.get(i) == Some(&'[') {
                let end = chars[i..]
                    .iter()
                    .position(|&ch| ch == ']')
                    .ok_or("Falta cerrar corchete ]")?;
                let col: String = chars[i + 1..i + end].iter().collect();
                i += end + 1;
                out.push(Tok::TableCol(tname, col));
            } else {
                out.push(Tok::Ident(tname));
            }
        } else if c == '[' {
            let end = chars[i..]
                .iter()
                .position(|&ch| ch == ']')
                .ok_or("Falta cerrar corchete ]")?;
            out.push(Tok::Bracket(chars[i + 1..i + end].iter().collect()));
            i += end + 1;
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.') {
                i += 1;
            }
            let ident: String = chars[start..i].iter().collect();
            if chars.get(i) == Some(&'[') {
                let end = chars[i..]
                    .iter()
                    .position(|&ch| ch == ']')
                    .ok_or("Falta cerrar corchete ]")?;
                let col: String = chars[i + 1..i + end].iter().collect();
                i += end + 1;
                out.push(Tok::TableCol(ident, col));
            } else {
                out.push(Tok::Ident(ident));
            }
        } else {
            let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
            let op2 = match two.as_str() {
                "<>" => Some("<>"),
                "<=" => Some("<="),
                ">=" => Some(">="),
                "&&" => Some("&&"),
                "||" => Some("||"),
                _ => None,
            };
            if let Some(op) = op2 {
                out.push(Tok::Op(op));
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
                ';' => ",", // Spanish locale DAX uses ';' as argument separator too
                other => return Err(format!("Carácter inesperado en DAX: '{other}'")),
            };
            out.push(Tok::Op(op));
            i += 1;
        }
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        t
    }

    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Tok::Op(o)) if *o == op)
    }

    fn expect_op(&mut self, op: &str) -> Result<(), String> {
        if self.is_op(op) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("Se esperaba '{op}'"))
        }
    }

    fn expr(&mut self) -> Result<DaxExpr, String> {
        self.or()
    }

    fn or(&mut self) -> Result<DaxExpr, String> {
        let mut left = self.and()?;
        while self.is_op("||") {
            self.pos += 1;
            let right = self.and()?;
            left = DaxExpr::Bin(DaxOp::Or, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<DaxExpr, String> {
        let mut left = self.cmp()?;
        while self.is_op("&&") {
            self.pos += 1;
            let right = self.cmp()?;
            left = DaxExpr::Bin(DaxOp::And, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn cmp(&mut self) -> Result<DaxExpr, String> {
        let left = self.add()?;
        let op = match self.peek() {
            Some(Tok::Op("=")) => DaxOp::Eq,
            Some(Tok::Op("<>")) => DaxOp::Ne,
            Some(Tok::Op("<")) => DaxOp::Lt,
            Some(Tok::Op("<=")) => DaxOp::Le,
            Some(Tok::Op(">")) => DaxOp::Gt,
            Some(Tok::Op(">=")) => DaxOp::Ge,
            _ => return Ok(left),
        };
        self.pos += 1;
        let right = self.add()?;
        Ok(DaxExpr::Bin(op, Box::new(left), Box::new(right)))
    }

    fn add(&mut self) -> Result<DaxExpr, String> {
        let mut left = self.mul()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op("+")) => DaxOp::Add,
                Some(Tok::Op("-")) => DaxOp::Sub,
                Some(Tok::Op("&")) => DaxOp::Concat,
                _ => return Ok(left),
            };
            self.pos += 1;
            let right = self.mul()?;
            left = DaxExpr::Bin(op, Box::new(left), Box::new(right));
        }
    }

    fn mul(&mut self) -> Result<DaxExpr, String> {
        let mut left = self.unary()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op("*")) => DaxOp::Mul,
                Some(Tok::Op("/")) => DaxOp::Div,
                _ => return Ok(left),
            };
            self.pos += 1;
            let right = self.unary()?;
            left = DaxExpr::Bin(op, Box::new(left), Box::new(right));
        }
    }

    fn unary(&mut self) -> Result<DaxExpr, String> {
        if self.is_op("-") {
            self.pos += 1;
            return Ok(DaxExpr::Neg(Box::new(self.unary()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<DaxExpr, String> {
        match self.next() {
            Some(Tok::Num(n, is_int)) => Ok(DaxExpr::Lit(if is_int && n.abs() < 9.0e15 {
                Value::Int(n as i64)
            } else {
                Value::Float(n)
            })),
            Some(Tok::Str(s)) => Ok(DaxExpr::Lit(Value::text(s))),
            Some(Tok::TableCol(t, c)) => Ok(DaxExpr::TableCol(t, c)),
            Some(Tok::Bracket(b)) => Ok(DaxExpr::Bracket(b)),
            Some(Tok::Op("(")) => {
                let e = self.expr()?;
                self.expect_op(")")?;
                Ok(e)
            }
            Some(Tok::Ident(id)) => {
                if self.is_op("(") {
                    self.pos += 1;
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
                    Ok(DaxExpr::Call(id.to_uppercase(), args))
                } else {
                    match id.to_uppercase().as_str() {
                        "TRUE" => Ok(DaxExpr::Lit(Value::Bool(true))),
                        "FALSE" => Ok(DaxExpr::Lit(Value::Bool(false))),
                        _ => Ok(DaxExpr::Ident(id)),
                    }
                }
            }
            Some(Tok::Op(op)) => Err(format!("Operador inesperado '{op}'")),
            None => Err("Expresión DAX incompleta".into()),
        }
    }
}

pub fn parse_dax(src: &str) -> Result<DaxExpr, String> {
    let toks = tokenize(src)?;
    if toks.is_empty() {
        return Err("La expresión DAX está vacía".into());
    }
    let mut p = Parser { toks, pos: 0 };
    let e = p.expr()?;
    if p.pos < p.toks.len() {
        return Err("Tokens inesperados al final de la expresión DAX".into());
    }
    Ok(e)
}

pub fn dax_function_hints() -> &'static [&'static str] {
    &[
        "SUM(Tabla[Col])",
        "SUMX(Tabla, expr)",
        "AVERAGE(Tabla[Col])",
        "AVERAGEX(Tabla, expr)",
        "COUNT(Tabla[Col])",
        "COUNTBLANK(Tabla[Col])",
        "DISTINCTCOUNT(Tabla[Col])",
        "COUNTROWS(Tabla)",
        "MIN(Tabla[Col])",
        "MAX(Tabla[Col])",
        "CALCULATE(expr, Tabla[Col] = \"val\")",
        "DIVIDE(a, b, 0)",
        "IF(cond, a, b)",
        "IFERROR(expr, 0)",
        "COALESCE(a, b)",
        "SWITCH(x, 1, \"A\", \"Otro\")",
        "UPPER(x)",
        "LEFT(x, 3)",
        "MID(x, 1, 3)",
        "SUBSTITUTE(x, \"a\", \"b\")",
        "CONTAINSSTRING(x, \"sub\")",
        "SQRT(x)",
        "POWER(x, 2)",
        "YEAR(x)",
        "MONTH(x)",
        "QUARTER(x)",
        "DATEDIFF(d1, d2, \"DAY\")",
        "RELATED(Tabla[Col])",
        "CALENDAR(DATE(2024,1,1), DATE(2024,12,31))",
        "FILTER(Tabla, cond)",
        "TOPN(5, Tabla, Tabla[Col])",
        "SUMMARIZE(Tabla, Tabla[Col], \"Total\", SUM(Tabla[Val]))",
    ]
}

/// Evaluation context: all loaded tables, optional current row `(table_name, row_idx)`,
/// and optional row-subset filter per table.
pub struct DaxContext<'a> {
    pub tables: &'a [Table],
    pub measures: &'a [Measure],
    pub relationships: &'a [Relationship],
    pub row_ctx: Option<(&'a str, usize)>,
    pub row_filters: &'a [(&'a str, Vec<usize>)],
}

impl<'a> DaxContext<'a> {
    fn find_table(&self, name: &str) -> Result<&'a Table, String> {
        self.tables
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("No se encontró la tabla '{name}'"))
    }

    fn table_rows(&self, table: &Table) -> Vec<usize> {
        if let Some((_, rows)) = self
            .row_filters
            .iter()
            .find(|(tn, _)| tn.eq_ignore_ascii_case(&table.name))
        {
            rows.clone()
        } else {
            (0..table.row_count()).collect()
        }
    }
}

pub fn eval_dax(expr: &DaxExpr, ctx: &DaxContext<'_>) -> Result<Value, String> {
    match expr {
        DaxExpr::Lit(v) => Ok(v.clone()),
        DaxExpr::Ident(id) => Ok(Value::text(id)),
        DaxExpr::TableCol(tname, cname) => {
            let (rt, ri) = ctx
                .row_ctx
                .ok_or_else(|| format!("'{tname}[{cname}]' requiere contexto de fila (use SUM, AVERAGE, etc. en medidas)"))?;
            if !rt.eq_ignore_ascii_case(tname) {
                return Err(format!("'{tname}[{cname}]' pertenece a otra tabla; use RELATED o una agregación"));
            }
            let t = ctx.find_table(tname)?;
            let ci = t.require_column(cname)?;
            Ok(t.columns[ci].values[ri].clone())
        }
        DaxExpr::Bracket(name) => {
            if let Some((rt, ri)) = ctx.row_ctx {
                if let Ok(t) = ctx.find_table(rt) {
                    if let Some(ci) = t.column_index(name) {
                        return Ok(t.columns[ci].values[ri].clone());
                    }
                }
            }
            if let Some(m) = ctx.measures.iter().find(|m| m.name.eq_ignore_ascii_case(name)) {
                let parsed = parse_dax(&m.expression)?;
                return eval_dax(&parsed, ctx);
            }
            Err(format!("No se encontró la columna o medida '[{name}]'"))
        }
        DaxExpr::Neg(e) => match eval_dax(e, ctx)? {
            Value::Null => Ok(Value::Null),
            Value::Int(i) => Ok(Value::Int(-i)),
            Value::Float(f) => Ok(Value::Float(-f)),
            other => Err(format!("No se puede negar '{}'", other.display())),
        },
        DaxExpr::Not(e) => Ok(Value::Bool(!as_bool(&eval_dax(e, ctx)?))),
        DaxExpr::Bin(op, a, b) => {
            let va = eval_dax(a, ctx)?;
            let vb = eval_dax(b, ctx)?;
            eval_bin(*op, va, vb)
        }
        DaxExpr::Call(func, args) => eval_call(func, args, ctx),
    }
}

fn as_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Int(i) => *i != 0,
        Value::Float(f) => *f != 0.0,
        _ => false,
    }
}

fn eval_bin(op: DaxOp, a: Value, b: Value) -> Result<Value, String> {
    match op {
        DaxOp::And => Ok(Value::Bool(as_bool(&a) && as_bool(&b))),
        DaxOp::Or => Ok(Value::Bool(as_bool(&a) || as_bool(&b))),
        DaxOp::Concat => Ok(Value::text(format!("{}{}", a.as_text(), b.as_text()))),
        DaxOp::Eq => Ok(Value::Bool(a.compare(&b) == Ordering::Equal)),
        DaxOp::Ne => Ok(Value::Bool(a.compare(&b) != Ordering::Equal)),
        DaxOp::Lt | DaxOp::Le | DaxOp::Gt | DaxOp::Ge => {
            if a.is_null() || b.is_null() {
                return Ok(Value::Bool(false));
            }
            let ord = a.compare(&b);
            Ok(Value::Bool(match op {
                DaxOp::Lt => ord == Ordering::Less,
                DaxOp::Le => ord != Ordering::Greater,
                DaxOp::Gt => ord == Ordering::Greater,
                _ => ord != Ordering::Less,
            }))
        }
        DaxOp::Add | DaxOp::Sub | DaxOp::Mul | DaxOp::Div => {
            if a.is_null() && b.is_null() {
                return Ok(Value::Null);
            }
            let x = if a.is_null() { 0.0 } else { a.as_f64().ok_or("Valor no numérico")? };
            let y = if b.is_null() { 0.0 } else { b.as_f64().ok_or("Valor no numérico")? };
            match op {
                DaxOp::Add => Ok(Value::Float(x + y)),
                DaxOp::Sub => Ok(Value::Float(x - y)),
                DaxOp::Mul => Ok(Value::Float(x * y)),
                _ if y == 0.0 => Ok(Value::Null),
                _ => Ok(Value::Float(x / y)),
            }
        }
    }
}

fn eval_call(func: &str, args: &[DaxExpr], ctx: &DaxContext<'_>) -> Result<Value, String> {
    match func {
        "BLANK" => Ok(Value::Null),
        "TODAY" => Ok(Value::Date(Local::now().date_naive())),
        "DATE" => {
            if args.len() != 3 {
                return Err("DATE requiere 3 argumentos (año, mes, día)".into());
            }
            let y = eval_dax(&args[0], ctx)?.as_f64().ok_or("Año inválido")? as i32;
            let m = eval_dax(&args[1], ctx)?.as_f64().ok_or("Mes inválido")? as u32;
            let d = eval_dax(&args[2], ctx)?.as_f64().ok_or("Día inválido")? as u32;
            let nd = NaiveDate::from_ymd_opt(y, m, d).ok_or("Fecha inválida en DATE()")?;
            Ok(Value::Date(nd))
        }
        "IF" => {
            if !(2..=3).contains(&args.len()) {
                return Err("IF requiere 2 o 3 argumentos".into());
            }
            let cond = eval_dax(&args[0], ctx)?;
            if as_bool(&cond) {
                eval_dax(&args[1], ctx)
            } else if args.len() == 3 {
                eval_dax(&args[2], ctx)
            } else {
                Ok(Value::Null)
            }
        }
        "SWITCH" => {
            if args.len() < 3 {
                return Err("SWITCH requiere al menos 3 argumentos".into());
            }
            let target = eval_dax(&args[0], ctx)?;
            let mut i = 1;
            while i + 1 < args.len() {
                let cand = eval_dax(&args[i], ctx)?;
                if target.compare(&cand) == Ordering::Equal {
                    return eval_dax(&args[i + 1], ctx);
                }
                i += 2;
            }
            if i < args.len() {
                eval_dax(&args[i], ctx)
            } else {
                Ok(Value::Null)
            }
        }
        "AND" => {
            if args.len() != 2 {
                return Err("AND requiere 2 argumentos".into());
            }
            Ok(Value::Bool(
                as_bool(&eval_dax(&args[0], ctx)?) && as_bool(&eval_dax(&args[1], ctx)?),
            ))
        }
        "OR" => {
            if args.len() != 2 {
                return Err("OR requiere 2 argumentos".into());
            }
            Ok(Value::Bool(
                as_bool(&eval_dax(&args[0], ctx)?) || as_bool(&eval_dax(&args[1], ctx)?),
            ))
        }
        "NOT" => {
            if args.len() != 1 {
                return Err("NOT requiere 1 argumento".into());
            }
            Ok(Value::Bool(!as_bool(&eval_dax(&args[0], ctx)?)))
        }
        "ISBLANK" => {
            if args.len() != 1 {
                return Err("ISBLANK requiere 1 argumento".into());
            }
            Ok(Value::Bool(eval_dax(&args[0], ctx)?.is_blank()))
        }
        "DIVIDE" => {
            if !(2..=3).contains(&args.len()) {
                return Err("DIVIDE requiere 2 o 3 argumentos".into());
            }
            let num = eval_dax(&args[0], ctx)?.as_f64().unwrap_or(0.0);
            let den = eval_dax(&args[1], ctx)?.as_f64().unwrap_or(0.0);
            if den == 0.0 {
                if args.len() == 3 {
                    eval_dax(&args[2], ctx)
                } else {
                    Ok(Value::Null)
                }
            } else {
                Ok(Value::Float(num / den))
            }
        }
        "SUM" | "AVERAGE" | "MIN" | "MAX" | "COUNT" | "COUNTA" | "DISTINCTCOUNT" => {
            let col_expr = args
                .first()
                .ok_or_else(|| format!("{func} requiere una referencia a columna"))?;
            let (t, ci) = resolve_col_expr(col_expr, ctx)?;
            let rows = ctx.table_rows(t);
            let vals: Vec<&Value> = rows.iter().map(|&r| &t.columns[ci].values[r]).collect();
            Ok(match func {
                "SUM" => Value::Float(vals.iter().filter_map(|v| v.as_f64()).sum()),
                "AVERAGE" => {
                    let nums: Vec<f64> = vals.iter().filter_map(|v| v.as_f64()).collect();
                    if nums.is_empty() {
                        Value::Null
                    } else {
                        Value::Float(nums.iter().sum::<f64>() / nums.len() as f64)
                    }
                }
                "MIN" => vals
                    .iter()
                    .filter(|v| !v.is_null())
                    .min_by(|a, b| a.compare(b))
                    .cloned()
                    .cloned()
                    .unwrap_or(Value::Null),
                "MAX" => vals
                    .iter()
                    .filter(|v| !v.is_null())
                    .max_by(|a, b| a.compare(b))
                    .cloned()
                    .cloned()
                    .unwrap_or(Value::Null),
                "COUNT" | "COUNTA" => Value::Int(vals.iter().filter(|v| !v.is_null()).count() as i64),
                "DISTINCTCOUNT" => {
                    let set: HashSet<HashKey> =
                        vals.iter().filter(|v| !v.is_null()).map(|v| HashKey((*v).clone())).collect();
                    Value::Int(set.len() as i64)
                }
                _ => Value::Null,
            })
        }
        "COUNTROWS" => {
            let t_expr = args.first().ok_or("COUNTROWS requiere una tabla")?;
            let tname = match t_expr {
                DaxExpr::Ident(n) | DaxExpr::Bracket(n) => n.as_str(),
                _ => return Err("COUNTROWS espera el nombre de una tabla".into()),
            };
            let t = ctx.find_table(tname)?;
            Ok(Value::Int(ctx.table_rows(t).len() as i64))
        }
        "COUNTBLANK" => {
            let col_expr = args.first().ok_or("COUNTBLANK requiere una columna")?;
            let (t, ci) = resolve_col_expr(col_expr, ctx)?;
            let rows = ctx.table_rows(t);
            let count = rows.iter().filter(|&&r| t.columns[ci].values[r].is_blank()).count();
            Ok(Value::Int(count as i64))
        }
        "SUMX" | "AVERAGEX" | "MINX" | "MAXX" => {
            if args.len() < 2 {
                return Err(format!("{func} requiere (Tabla, Expresión)"));
            }
            let tname = match &args[0] {
                DaxExpr::Ident(n) | DaxExpr::Bracket(n) => n.as_str(),
                _ => return Err(format!("{func} espera el nombre de una tabla como 1er argumento")),
            };
            let t = ctx.find_table(tname)?;
            let rows = ctx.table_rows(t);
            let mut vals: Vec<f64> = Vec::new();
            for r in rows {
                let sub_ctx = DaxContext {
                    tables: ctx.tables,
                    measures: ctx.measures,
                    relationships: ctx.relationships,
                    row_ctx: Some((t.name.as_str(), r)),
                    row_filters: ctx.row_filters,
                };
                if let Some(n) = eval_dax(&args[1], &sub_ctx)?.as_f64() {
                    vals.push(n);
                }
            }
            Ok(match func {
                "SUMX" => Value::Float(vals.iter().sum()),
                "AVERAGEX" => {
                    if vals.is_empty() {
                        Value::Null
                    } else {
                        Value::Float(vals.iter().sum::<f64>() / vals.len() as f64)
                    }
                }
                "MINX" => vals.into_iter().reduce(f64::min).map_or(Value::Null, Value::Float),
                _ => vals.into_iter().reduce(f64::max).map_or(Value::Null, Value::Float),
            })
        }
        "IFERROR" => {
            if args.len() < 2 {
                return Err("IFERROR requiere (valor, valor_si_error)".into());
            }
            match eval_dax(&args[0], ctx) {
                Ok(v) if !v.is_error() => Ok(v),
                _ => eval_dax(&args[1], ctx),
            }
        }
        "COALESCE" => {
            for a in args {
                let v = eval_dax(a, ctx)?;
                if !v.is_blank() {
                    return Ok(v);
                }
            }
            Ok(Value::Null)
        }
        "ISNUMBER" => {
            let a = args.first().ok_or("ISNUMBER requiere 1 argumento")?;
            let v = eval_dax(a, ctx)?;
            Ok(Value::Bool(matches!(v, Value::Int(_) | Value::Float(_))))
        }
        "ISTEXT" => {
            let a = args.first().ok_or("ISTEXT requiere 1 argumento")?;
            let v = eval_dax(a, ctx)?;
            Ok(Value::Bool(matches!(v, Value::Text(_))))
        }
        "NOW" => Ok(Value::DateTime(Local::now().naive_local())),
        "RELATED" => {
            let (cur_table, cur_row) = ctx
                .row_ctx
                .ok_or("RELATED requiere un contexto de fila (columna calculada o iterador)")?;
            let col_expr = args.first().ok_or("RELATED requiere Tabla[Columna]")?;
            let (target_t, target_ci) = resolve_col_expr(col_expr, ctx)?;
            if target_t.name == cur_table {
                return Ok(target_t.columns[target_ci].values[cur_row].clone());
            }
            let src_t = ctx.find_table(cur_table)?;
            // Find relationship between cur_table and target_t.name
            let (src_col, dst_col) = ctx
                .relationships
                .iter()
                .find_map(|rel| {
                    if rel.from_table == cur_table && rel.to_table == target_t.name {
                        Some((rel.from_col.as_str(), rel.to_col.as_str()))
                    } else if rel.to_table == cur_table && rel.from_table == target_t.name {
                        Some((rel.to_col.as_str(), rel.from_col.as_str()))
                    } else {
                        None
                    }
                })
                .ok_or_else(|| {
                    format!(
                        "No hay una relación activa entre '{}' y '{}'",
                        cur_table, target_t.name
                    )
                })?;
            let src_key_ci = src_t.require_column(src_col)?;
            let dst_key_ci = target_t.require_column(dst_col)?;
            let key_val = &src_t.columns[src_key_ci].values[cur_row];
            if key_val.is_null() {
                return Ok(Value::Null);
            }
            let key_str = key_val.display();
            for r in 0..target_t.row_count() {
                if target_t.columns[dst_key_ci].values[r].display() == key_str {
                    return Ok(target_t.columns[target_ci].values[r].clone());
                }
            }
            Ok(Value::Null)
        }
        "CALCULATE" => {
            if args.is_empty() {
                return Err("CALCULATE requiere al menos 1 argumento".into());
            }
            let mut new_filters: Vec<(String, Vec<usize>)> = ctx
                .row_filters
                .iter()
                .map(|(n, r)| ((*n).to_string(), r.clone()))
                .collect();

            for flt in &args[1..] {
                apply_calculate_filter(flt, ctx, &mut new_filters)?;
            }
            let borrowed: Vec<(&str, Vec<usize>)> =
                new_filters.iter().map(|(n, r)| (n.as_str(), r.clone())).collect();
            let sub_ctx = DaxContext {
                tables: ctx.tables,
                measures: ctx.measures,
                relationships: ctx.relationships,
                row_ctx: ctx.row_ctx,
                row_filters: &borrowed,
            };
            eval_dax(&args[0], &sub_ctx)
        }
        "UPPER" | "LOWER" | "TRIM" | "LEN" | "LEFT" | "RIGHT" | "MID" | "SUBSTITUTE"
        | "CONTAINSSTRING" | "CONCATENATE" | "ABS" | "ROUND" | "SQRT" | "POWER" | "MOD" | "INT"
        | "YEAR" | "MONTH" | "DAY" | "QUARTER" | "WEEKDAY" | "DATEDIFF" => {
            eval_scalar_func(func, args, ctx)
        }
        _ => Err(format!("Función DAX desconocida: {func}")),
    }
}

fn eval_scalar_func(func: &str, args: &[DaxExpr], ctx: &DaxContext<'_>) -> Result<Value, String> {
    if args.is_empty() {
        return Err(format!("{func} requiere al menos 1 argumento"));
    }
    let a = eval_dax(&args[0], ctx)?;
    if a.is_null() {
        return Ok(Value::Null);
    }
    Ok(match func {
        "UPPER" => Value::text(a.as_text().to_uppercase()),
        "LOWER" => Value::text(a.as_text().to_lowercase()),
        "TRIM" => Value::text(a.as_text().trim()),
        "LEN" => Value::Int(a.as_text().chars().count() as i64),
        "LEFT" => {
            let n = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(1.0).max(0.0) as usize;
            Value::text(a.as_text().chars().take(n).collect::<String>())
        }
        "RIGHT" => {
            let n = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(1.0).max(0.0) as usize;
            let chars: Vec<char> = a.as_text().chars().collect();
            let start = chars.len().saturating_sub(n);
            Value::text(chars[start..].iter().collect::<String>())
        }
        "CONCATENATE" => {
            let b = args.get(1).map(|e| eval_dax(e, ctx)).transpose()?.unwrap_or(Value::Null);
            Value::text(format!("{}{}", a.as_text(), b.as_text()))
        }
        "MID" => {
            let start = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(1.0).max(1.0) as usize;
            let len = args.get(2).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(1.0).max(0.0) as usize;
            let s: String = a.as_text().chars().skip(start - 1).take(len).collect();
            Value::text(s)
        }
        "SUBSTITUTE" => {
            let old = args.get(1).map(|e| eval_dax(e, ctx)).transpose()?.unwrap_or(Value::Null).as_text();
            let new = args.get(2).map(|e| eval_dax(e, ctx)).transpose()?.unwrap_or(Value::Null).as_text();
            Value::text(a.as_text().replace(&old, &new))
        }
        "CONTAINSSTRING" => {
            let sub = args.get(1).map(|e| eval_dax(e, ctx)).transpose()?.unwrap_or(Value::Null).as_text().to_lowercase();
            Value::Bool(a.as_text().to_lowercase().contains(&sub))
        }
        "ABS" => Value::Float(a.as_f64().ok_or("ABS requiere un número")?.abs()),
        "ROUND" => {
            let x = a.as_f64().ok_or("ROUND requiere un número")?;
            let d = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
            let f = 10f64.powi(d);
            Value::Float((x * f).round() / f)
        }
        "SQRT" => {
            let x = a.as_f64().ok_or("SQRT requiere un número")?;
            if x < 0.0 {
                return Err("SQRT de número negativo".into());
            }
            Value::Float(x.sqrt())
        }
        "POWER" => {
            let x = a.as_f64().ok_or("POWER requiere un número")?;
            let p = args.get(1).map(|e| eval_dax(e, ctx)).transpose()?.and_then(|v| v.as_f64()).ok_or("POWER requiere exponente")?;
            Value::Float(x.powf(p))
        }
        "MOD" => {
            let x = a.as_f64().ok_or("MOD requiere un número")?;
            let y = args.get(1).map(|e| eval_dax(e, ctx)).transpose()?.and_then(|v| v.as_f64()).ok_or("MOD requiere divisor")?;
            if y == 0.0 {
                return Err("MOD división por cero".into());
            }
            Value::Float(x % y)
        }
        "INT" => {
            let x = a.as_f64().ok_or("INT requiere un número")?;
            Value::Int(x.floor() as i64)
        }
        "YEAR" | "MONTH" | "DAY" | "QUARTER" | "WEEKDAY" => {
            let d = match a.convert(DataType::Date) {
                Value::Date(d) => d,
                _ => return Err(format!("{func}: '{}' no es una fecha", a.display())),
            };
            Value::Int(match func {
                "YEAR" => d.year() as i64,
                "MONTH" => d.month() as i64,
                "QUARTER" => ((d.month() - 1) / 3 + 1) as i64,
                "WEEKDAY" => (d.weekday().number_from_sunday()) as i64,
                _ => d.day() as i64,
            })
        }
        "DATEDIFF" => {
            let b = args.get(1).map(|e| eval_dax(e, ctx)).transpose()?.unwrap_or(Value::Null);
            let unit = args.get(2).map(|e| eval_dax(e, ctx)).transpose()?.unwrap_or_else(|| Value::text("DAY")).as_text().to_uppercase();
            let d1 = match a.convert(DataType::Date) {
                Value::Date(d) => d,
                _ => return Err("DATEDIFF: 1er argumento no es una fecha".into()),
            };
            let d2 = match b.convert(DataType::Date) {
                Value::Date(d) => d,
                _ => return Err("DATEDIFF: 2do argumento no es una fecha".into()),
            };
            let days = (d2 - d1).num_days();
            let diff = match unit.as_str() {
                "YEAR" => (d2.year() - d1.year()) as i64,
                "MONTH" => ((d2.year() - d1.year()) * 12 + (d2.month() as i32 - d1.month() as i32)) as i64,
                "QUARTER" => {
                    let q1 = d1.year() * 4 + ((d1.month() as i32 - 1) / 3);
                    let q2 = d2.year() * 4 + ((d2.month() as i32 - 1) / 3);
                    (q2 - q1) as i64
                }
                "WEEK" => days / 7,
                _ => days,
            };
            Value::Int(diff)
        }
        _ => unreachable!(),
    })
}

fn resolve_col_expr<'a>(expr: &DaxExpr, ctx: &DaxContext<'a>) -> Result<(&'a Table, usize), String> {
    match expr {
        DaxExpr::TableCol(tname, cname) => {
            let t = ctx.find_table(tname)?;
            let ci = t.require_column(cname)?;
            Ok((t, ci))
        }
        DaxExpr::Bracket(cname) => {
            if let Some((rt, _)) = ctx.row_ctx {
                if let Ok(t) = ctx.find_table(rt) {
                    if let Some(ci) = t.column_index(cname) {
                        return Ok((t, ci));
                    }
                }
            }
            for t in ctx.tables {
                if let Some(ci) = t.column_index(cname) {
                    return Ok((t, ci));
                }
            }
            Err(format!("No se encontró la columna '[{cname}]'"))
        }
        _ => Err("Se esperaba una columna como Tabla[Columna]".into()),
    }
}

fn apply_calculate_filter(
    flt: &DaxExpr,
    ctx: &DaxContext<'_>,
    filters: &mut Vec<(String, Vec<usize>)>,
) -> Result<(), String> {
    let DaxExpr::Bin(op, lhs, rhs) = flt else {
        return Err("Filtro no soportado en CALCULATE (use Tabla[Col] = valor)".into());
    };
    let (t, ci) = resolve_col_expr(lhs, ctx)?;
    let target = eval_dax(rhs, ctx)?;
    let base_rows = if let Some((_, existing)) = filters.iter().find(|(n, _)| n.eq_ignore_ascii_case(&t.name)) {
        existing.clone()
    } else {
        (0..t.row_count()).collect()
    };
    let matching: Vec<usize> = base_rows
        .into_iter()
        .filter(|&r| {
            eval_bin(*op, t.columns[ci].values[r].clone(), target.clone())
                .map(|v| as_bool(&v))
                .unwrap_or(false)
        })
        .collect();
    if let Some((_, slot)) = filters.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&t.name)) {
        *slot = matching;
    } else {
        filters.push((t.name.clone(), matching));
    }
    Ok(())
}

/// Evaluates a DAX Calculated Column (`Nombre = <expr>`) and appends it to `table`.
pub fn add_calculated_column(
    table: &mut Table,
    all_tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    formula: &str,
) -> Result<String, String> {
    let (col_name, expr_src) = split_assignment(formula)?;
    let expr = parse_dax(&expr_src)?;
    let mut values = Vec::with_capacity(table.row_count());
    for r in 0..table.row_count() {
        let ctx = DaxContext {
            tables: all_tables,
            measures,
            relationships,
            row_ctx: Some((&table.name, r)),
            row_filters: &[],
        };
        values.push(eval_dax(&expr, &ctx)?);
    }
    let dtype = super::value::native_type(values.iter());
    let final_name = table.unique_name(&col_name);
    table.columns.push(Column::new(final_name.clone(), dtype, values));
    Ok(final_name)
}

/// Evaluates a DAX Calculated Table (`Nombre = CALENDAR(...) | SUMMARIZE(...) | VALUES(...)`).
pub fn eval_calculated_table(
    all_tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    formula: &str,
) -> Result<Table, String> {
    let (table_name, expr_src) = split_assignment(formula)?;
    let expr = parse_dax(&expr_src)?;
    let ctx = DaxContext {
        tables: all_tables,
        measures,
        relationships,
        row_ctx: None,
        row_filters: &[],
    };
    let DaxExpr::Call(func, args) = expr else {
        return Err("Una tabla calculada debe usar CALENDAR(...), SUMMARIZE(...) o VALUES(...)".into());
    };
    match func.as_str() {
        "CALENDAR" => {
            if args.len() != 2 {
                return Err("CALENDAR requiere 2 fechas: CALENDAR(DATE(2024,1,1), DATE(2024,12,31))".into());
            }
            let d1 = match eval_dax(&args[0], &ctx)?.convert(DataType::Date) {
                Value::Date(d) => d,
                _ => return Err("Primer argumento de CALENDAR debe ser fecha".into()),
            };
            let d2 = match eval_dax(&args[1], &ctx)?.convert(DataType::Date) {
                Value::Date(d) => d,
                _ => return Err("Segundo argumento de CALENDAR debe ser fecha".into()),
            };
            let mut dates = Vec::new();
            let mut years = Vec::new();
            let mut months = Vec::new();
            let mut cur = d1;
            while cur <= d2 && dates.len() < 5000 {
                dates.push(Value::Date(cur));
                years.push(Value::Int(cur.year() as i64));
                months.push(Value::Int(cur.month() as i64));
                cur = cur.succ_opt().unwrap_or(d2.succ_opt().unwrap_or(cur));
                if cur == d1 {
                    break;
                }
            }
            Ok(Table::new(
                table_name,
                vec![
                    Column::new("Date", DataType::Date, dates),
                    Column::new("Año", DataType::Integer, years),
                    Column::new("Mes", DataType::Integer, months),
                ],
            ))
        }
        "VALUES" | "DISTINCT" => {
            let (t, ci) = resolve_col_expr(args.first().ok_or("Se esperaba una columna")?, &ctx)?;
            let mut seen = HashSet::new();
            let mut vals = Vec::new();
            for v in &t.columns[ci].values {
                if seen.insert(HashKey(v.clone())) {
                    vals.push(v.clone());
                }
            }
            Ok(Table::new(
                table_name,
                vec![Column::new(t.columns[ci].name.clone(), t.columns[ci].dtype, vals)],
            ))
        }
        "SUMMARIZE" => {
            if args.len() < 2 {
                return Err("SUMMARIZE requiere Tabla, Tabla[ColGrupo], [\"Nombre\", expr]".into());
            }
            let tname = match &args[0] {
                DaxExpr::Ident(n) | DaxExpr::Bracket(n) => n.as_str(),
                _ => return Err("Primer argumento de SUMMARIZE debe ser el nombre de la tabla".into()),
            };
            let src_t = ctx.find_table(tname)?;
            let (_, group_ci) = resolve_col_expr(&args[1], &ctx)?;
            let mut groups: BTreeMap<String, (Value, Vec<usize>)> = BTreeMap::new();
            for r in 0..src_t.row_count() {
                let v = src_t.columns[group_ci].values[r].clone();
                let key = v.display();
                groups.entry(key).or_insert_with(|| (v, Vec::new())).1.push(r);
            }
            let mut cols = vec![Column::new(
                src_t.columns[group_ci].name.clone(),
                src_t.columns[group_ci].dtype,
                groups.values().map(|(v, _)| v.clone()).collect(),
            )];
            let mut i = 2;
            while i + 1 < args.len() {
                let col_title = eval_dax(&args[i], &ctx)?.as_text();
                let agg_expr = &args[i + 1];
                let mut agg_vals = Vec::with_capacity(groups.len());
                for (_, (_, rows)) in &groups {
                    let rf = [(src_t.name.as_str(), rows.clone())];
                    let sub_ctx = DaxContext {
                        tables: all_tables,
                        measures,
                        relationships,
                        row_ctx: None,
                        row_filters: &rf,
                    };
                    agg_vals.push(eval_dax(agg_expr, &sub_ctx)?);
                }
                let dtype = super::value::native_type(agg_vals.iter());
                cols.push(Column::new(col_title, dtype, agg_vals));
                i += 2;
            }
            Ok(Table::new(table_name, cols))
        }
        "FILTER" => {
            if args.len() < 2 {
                return Err("FILTER requiere (Tabla, Condición)".into());
            }
            let tname = match &args[0] {
                DaxExpr::Ident(n) | DaxExpr::Bracket(n) => n.as_str(),
                _ => return Err("FILTER espera el nombre de una tabla".into()),
            };
            let src_t = ctx.find_table(tname)?;
            let mut keep = Vec::new();
            for r in 0..src_t.row_count() {
                let row_ctx = DaxContext {
                    tables: all_tables,
                    measures,
                    relationships,
                    row_ctx: Some((src_t.name.as_str(), r)),
                    row_filters: &[],
                };
                if as_bool(&eval_dax(&args[1], &row_ctx)?) {
                    keep.push(r);
                }
            }
            let mut out = src_t.take_rows(&keep);
            out.name = table_name;
            Ok(out)
        }
        "TOPN" => {
            if args.len() < 3 {
                return Err("TOPN requiere (N, Tabla, ExpresiónOrden)".into());
            }
            let n = eval_dax(&args[0], &ctx)?
                .as_f64()
                .ok_or("TOPN requiere un número N")?
                .max(0.0) as usize;
            let tname = match &args[1] {
                DaxExpr::Ident(t) | DaxExpr::Bracket(t) => t.as_str(),
                _ => return Err("TOPN espera el nombre de una tabla".into()),
            };
            let src_t = ctx.find_table(tname)?;
            let mut scored: Vec<(usize, Value)> = (0..src_t.row_count())
                .map(|r| {
                    let row_ctx = DaxContext {
                        tables: all_tables,
                        measures,
                        relationships,
                        row_ctx: Some((src_t.name.as_str(), r)),
                        row_filters: &[],
                    };
                    let v = eval_dax(&args[2], &row_ctx).unwrap_or(Value::Null);
                    (r, v)
                })
                .collect();
            scored.sort_by(|a, b| b.1.compare(&a.1));
            let keep: Vec<usize> = scored.into_iter().take(n).map(|(r, _)| r).collect();
            let mut out = src_t.take_rows(&keep);
            out.name = table_name;
            Ok(out)
        }
        _ => Err(format!("Función de tabla DAX no soportada: {func}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tables() -> Vec<Table> {
        vec![Table::new(
            "Ventas",
            vec![
                Column::new(
                    "Producto",
                    DataType::Text,
                    vec![Value::text("A"), Value::text("B"), Value::text("A")],
                ),
                Column::new(
                    "Total",
                    DataType::Decimal,
                    vec![Value::Float(100.0), Value::Float(250.0), Value::Float(50.0)],
                ),
            ],
        )]
    }

    #[test]
    fn evaluates_measure_sum_and_calculate() {
        let tables = sample_tables();
        let ctx = DaxContext {
            tables: &tables,
            measures: &[],
            relationships: &[],
            row_ctx: None,
            row_filters: &[],
        };
        let sum = eval_dax(&parse_dax("SUM(Ventas[Total])").unwrap(), &ctx).unwrap();
        assert_eq!(sum, Value::Float(400.0));

        let calc = eval_dax(
            &parse_dax("CALCULATE(SUM(Ventas[Total]), Ventas[Producto] = \"A\")").unwrap(),
            &ctx,
        )
        .unwrap();
        assert_eq!(calc, Value::Float(150.0));
    }

    #[test]
    fn adds_calculated_column_and_table() {
        let mut tables = sample_tables();
        let copy = tables.clone();
        let name = add_calculated_column(
            &mut tables[0],
            &copy,
            &[],
            &[],
            "Nivel = IF(Ventas[Total] > 100, \"Alta\", \"Baja\")",
        )
        .unwrap();
        assert_eq!(name, "Nivel");
        assert_eq!(tables[0].columns[2].values[1], Value::text("Alta"));

        let cal = eval_calculated_table(
            &tables,
            &[],
            &[],
            "Calendario = CALENDAR(DATE(2024, 1, 1), DATE(2024, 1, 3))",
        )
        .unwrap();
        assert_eq!(cal.row_count(), 3);
        assert_eq!(cal.column_names(), vec!["Date", "Año", "Mes"]);
    }

    #[test]
    fn evaluates_extended_dax_functions() {
        let tables = sample_tables();
        let ctx = DaxContext {
            tables: &tables,
            measures: &[],
            relationships: &[],
            row_ctx: None,
            row_filters: &[],
        };
        let sumx = eval_dax(&parse_dax("SUMX(Ventas, Ventas[Total] * 2)").unwrap(), &ctx).unwrap();
        assert_eq!(sumx, Value::Float(800.0));

        let mid = eval_dax(&parse_dax("MID(\"PowerData\", 6, 4)").unwrap(), &ctx).unwrap();
        assert_eq!(mid, Value::text("Data"));

        let q = eval_dax(&parse_dax("QUARTER(DATE(2026, 8, 15))").unwrap(), &ctx).unwrap();
        assert_eq!(q, Value::Int(3));

        let filtered = eval_calculated_table(&tables, &[], &[], "SoloA = FILTER(Ventas, Ventas[Producto] = \"A\")").unwrap();
        assert_eq!(filtered.row_count(), 2);

        let top1 = eval_calculated_table(&tables, &[], &[], "Top1 = TOPN(1, Ventas, Ventas[Total])").unwrap();
        assert_eq!(top1.row_count(), 1);
        assert_eq!(top1.columns[1].values[0], Value::Float(250.0));
    }
}
