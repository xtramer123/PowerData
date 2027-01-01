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
    VarBlock {
        bindings: Vec<(String, DaxExpr)>,
        body: Box<DaxExpr>,
    },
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
        if matches!(self.peek(), Some(Tok::Ident(id)) if id.eq_ignore_ascii_case("VAR")) {
            let mut bindings = Vec::new();
            while matches!(self.peek(), Some(Tok::Ident(id)) if id.eq_ignore_ascii_case("VAR")) {
                self.pos += 1;
                let Some(Tok::Ident(name)) = self.next() else {
                    return Err("Se esperaba el nombre de la variable tras VAR".into());
                };
                self.expect_op("=")?;
                let val_expr = self.or()?;
                bindings.push((name, val_expr));
            }
            match self.next() {
                Some(Tok::Ident(id)) if id.eq_ignore_ascii_case("RETURN") => {}
                _ => return Err("Se esperaba RETURN después de las declaraciones VAR".into()),
            }
            let body = self.expr()?;
            return Ok(DaxExpr::VarBlock {
                bindings,
                body: Box::new(body),
            });
        }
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
        "MEDIAN(Tabla[Col])",
        "AVERAGEX(Tabla, expr)",
        "COUNT(Tabla[Col])",
        "COUNTX(Tabla, expr)",
        "COUNTAX(Tabla, expr)",
        "COUNTBLANK(Tabla[Col])",
        "DISTINCTCOUNT(Tabla[Col])",
        "COUNTROWS(Tabla)",
        "MIN(Tabla[Col])",
        "MAX(Tabla[Col])",
        "RANKX(Tabla, expr)",
        "CALCULATE(expr, Tabla[Col] = \"val\")",
        "CALCULATE(expr, ALL(Tabla))",
        "CALCULATE(expr, FILTER(Tabla, cond))",
        "CALCULATE(expr, KEEPFILTERS(Tabla[Col] = \"val\"))",
        "TOTALYTD(expr, Tabla[Fecha])",
        "TOTALQTD(expr, Tabla[Fecha])",
        "TOTALMTD(expr, Tabla[Fecha])",
        "SAMEPERIODLASTYEAR(Tabla[Fecha])",
        "DATEADD(Tabla[Fecha], -1, YEAR)",
        "DATESYTD(Tabla[Fecha])",
        "PREVIOUSYEAR(Tabla[Fecha])",
        "PREVIOUSQUARTER(Tabla[Fecha])",
        "PREVIOUSMONTH(Tabla[Fecha])",
        "SELECTEDVALUE(Tabla[Col], \"Todos\")",
        "HASONEVALUE(Tabla[Col])",
        "VAR x = expr RETURN x",
        "DIVIDE(a, b, 0)",
        "IF(cond, a, b)",
        "IFERROR(expr, 0)",
        "COALESCE(a, b)",
        "SWITCH(x, 1, \"A\", \"Otro\")",
        "FORMAT(val, \"$#,##0.00\")",
        "UPPER(x)",
        "LEFT(x, 3)",
        "MID(x, 1, 3)",
        "SUBSTITUTE(x, \"a\", \"b\")",
        "SEARCH(\"sub\", x)",
        "FIND(\"sub\", x)",
        "REPT(x, 3)",
        "EXACT(a, b)",
        "CONTAINSSTRING(x, \"sub\")",
        "ROUNDUP(x, 1)",
        "ROUNDDOWN(x, 1)",
        "CEILING(x, 5)",
        "FLOOR(x, 5)",
        "SQRT(x)",
        "POWER(x, 2)",
        "LOG(x, 10)",
        "LOG10(x)",
        "EXP(x)",
        "YEAR(x)",
        "MONTH(x)",
        "QUARTER(x)",
        "EOMONTH(fecha, 0)",
        "EDATE(fecha, 1)",
        "STARTOFYEAR(Tabla[Fecha])",
        "ENDOFYEAR(Tabla[Fecha])",
        "DATEDIFF(d1, d2, \"DAY\")",
        "RELATED(Tabla[Col])",
        "RELATEDTABLE(Tabla)",
        "CALENDAR(DATE(2024,1,1), DATE(2024,12,31))",
        "CALENDARAUTO()",
        "ROW(\"Total\", expr)",
        "FILTER(Tabla, cond)",
        "TOPN(5, Tabla, Tabla[Col])",
        "SUMMARIZE(Tabla, Tabla[Col], \"Total\", SUM(Tabla[Val]))",
    ]
}

pub const DAX_REFERENCE: &[(&str, &str, &str)] = &[
    ("Agregación", "SUM(Tabla[Col])", "Suma de valores numéricos."),
    ("Agregación", "AVERAGE(Tabla[Col])", "Promedio de valores numéricos."),
    ("Agregación", "MEDIAN(Tabla[Col])", "Mediana de valores numéricos."),
    ("Agregación", "MIN(Tabla[Col]) / MAX(Tabla[Col])", "Valor mínimo o máximo."),
    ("Agregación", "COUNT / COUNTA(Tabla[Col])", "Conteo de valores no nulos."),
    ("Agregación", "COUNTBLANK(Tabla[Col])", "Conteo de valores vacíos o nulos."),
    ("Agregación", "DISTINCTCOUNT(Tabla[Col])", "Conteo de valores distintos."),
    ("Agregación", "COUNTROWS(Tabla)", "Número de filas de una tabla o expresión."),
    ("Iteradores", "SUMX / AVERAGEX / MINX / MAXX(Tabla, expr)", "Evalúa expr fila a fila y agrega."),
    ("Iteradores", "COUNTX / COUNTAX(Tabla, expr)", "Cuenta resultados no vacíos fila a fila."),
    ("Iteradores", "RANKX(Tabla, expr)", "Ranking descendente del valor actual."),
    ("Filtro y contexto", "CALCULATE(expr, filtro1, ...)", "Evalúa expr modificando el contexto de filtro."),
    ("Filtro y contexto", "ALL(Tabla) / REMOVEFILTERS(Tabla)", "Quita los filtros activos de la tabla."),
    ("Filtro y contexto", "ALLEXCEPT(Tabla, ...)", "Mantiene contexto salvo filtros indicados."),
    ("Filtro y contexto", "KEEPFILTERS(Tabla[Col] = val)", "Intersecta con el filtro existente."),
    ("Filtro y contexto", "FILTER(Tabla, cond)", "Filtra una tabla fila por fila."),
    ("Filtro y contexto", "SELECTEDVALUE(Tabla[Col], default)", "Valor único en contexto o valor por defecto."),
    ("Filtro y contexto", "HASONEVALUE(Tabla[Col])", "Verdadero si hay un solo valor distinto."),
    ("Relaciones", "RELATED(Tabla[Col])", "Trae un valor de una tabla relacionada (contexto fila)."),
    ("Relaciones", "RELATEDTABLE(Tabla)", "Filas relacionadas desde la tabla actual."),
    ("Variables", "VAR x = expr1 RETURN expr2", "Declara variables locales reutilizables."),
    ("Inteligencia de tiempo", "TOTALYTD / TOTALQTD / TOTALMTD(expr, T[Fecha])", "Acumulado del año, trimestre o mes."),
    ("Inteligencia de tiempo", "SAMEPERIODLASTYEAR(T[Fecha])", "Mismo periodo del año anterior (en CALCULATE)."),
    ("Inteligencia de tiempo", "DATEADD(T[Fecha], n, DAY|MONTH|QUARTER|YEAR)", "Desplaza fechas (en CALCULATE)."),
    ("Inteligencia de tiempo", "DATESYTD(T[Fecha])", "Fechas del inicio de año al máximo actual."),
    ("Inteligencia de tiempo", "PREVIOUSYEAR / PREVIOUSQUARTER / PREVIOUSMONTH", "Periodo anterior completo (en CALCULATE)."),
    ("Inteligencia de tiempo", "EOMONTH(fecha, n) / EDATE(fecha, n)", "Fin de mes o suma de meses."),
    ("Inteligencia de tiempo", "STARTOFYEAR / ENDOFYEAR(T[Fecha])", "Primera o última fecha del año en contexto."),
    ("Tablas y consultas", "CALENDAR(d1, d2) / CALENDARAUTO()", "Genera tabla de calendario automática."),
    ("Tablas y consultas", "SUMMARIZE(T, T[Col], \"N\", expr)", "Agrupa y calcula medidas por categoría."),
    ("Tablas y consultas", "TOPN(n, T, expr) / VALUES(T[Col])", "Top N filas o valores distintos."),
    ("Tablas y consultas", "ROW(\"Col\", expr, ...)", "Construye una tabla de 1 fila."),
    ("Lógica y formato", "IF / SWITCH / DIVIDE / IFERROR / COALESCE", "Control condicional y división segura."),
    ("Lógica y formato", "FORMAT(val, fmt)", "Formatea números (\"$#,##0.00\", \"0.0%\") o fechas."),
    ("Texto y matemáticas", "UPPER/LOWER/TRIM/MID/SEARCH/FIND/REPT/EXACT", "Manipulación y búsqueda de texto."),
    ("Texto y matemáticas", "ROUND/ROUNDUP/ROUNDDOWN/CEILING/FLOOR/LOG/EXP", "Redondeo y funciones matemáticas."),
];

/// Evaluation context: all loaded tables, optional current row `(table_name, row_idx)`,
/// optional row-subset filter per table, and local `VAR` bindings.
pub struct DaxContext<'a> {
    pub tables: &'a [Table],
    pub measures: &'a [Measure],
    pub relationships: &'a [Relationship],
    pub row_ctx: Option<(&'a str, usize)>,
    pub row_filters: &'a [(&'a str, Vec<usize>)],
    pub vars: &'a [(String, Value)],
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
        DaxExpr::Ident(id) => {
            if let Some((_, val)) = ctx.vars.iter().rev().find(|(k, _)| k.eq_ignore_ascii_case(id)) {
                return Ok(val.clone());
            }
            Ok(Value::text(id))
        }
        DaxExpr::VarBlock { bindings, body } => {
            let mut local_vars = ctx.vars.to_vec();
            for (name, val_expr) in bindings {
                let sub_ctx = DaxContext {
                    tables: ctx.tables,
                    measures: ctx.measures,
                    relationships: ctx.relationships,
                    row_ctx: ctx.row_ctx,
                    row_filters: ctx.row_filters,
                    vars: &local_vars,
                };
                let val = eval_dax(val_expr, &sub_ctx)?;
                local_vars.push((name.clone(), val));
            }
            let body_ctx = DaxContext {
                tables: ctx.tables,
                measures: ctx.measures,
                relationships: ctx.relationships,
                row_ctx: ctx.row_ctx,
                row_filters: ctx.row_filters,
                vars: &local_vars,
            };
            eval_dax(body, &body_ctx)
        }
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
        "SUM" | "AVERAGE" | "MEDIAN" | "MIN" | "MAX" | "COUNT" | "COUNTA" | "DISTINCTCOUNT" => {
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
                "MEDIAN" => {
                    let mut nums: Vec<f64> = vals.iter().filter_map(|v| v.as_f64()).collect();
                    if nums.is_empty() {
                        Value::Null
                    } else {
                        nums.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
                        let mid = nums.len() / 2;
                        if nums.len() % 2 == 1 {
                            Value::Float(nums[mid])
                        } else {
                            Value::Float((nums[mid - 1] + nums[mid]) / 2.0)
                        }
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
            let (_, rows) = resolve_table_and_rows(t_expr, ctx)?;
            Ok(Value::Int(rows.len() as i64))
        }
        "COUNTBLANK" => {
            let col_expr = args.first().ok_or("COUNTBLANK requiere una columna")?;
            let (t, ci) = resolve_col_expr(col_expr, ctx)?;
            let rows = ctx.table_rows(t);
            let count = rows.iter().filter(|&&r| t.columns[ci].values[r].is_blank()).count();
            Ok(Value::Int(count as i64))
        }
        "SELECTEDVALUE" => {
            let col_expr = args.first().ok_or("SELECTEDVALUE requiere Tabla[Columna]")?;
            let (t, ci) = resolve_col_expr(col_expr, ctx)?;
            let rows = ctx.table_rows(t);
            let distinct = distinct_non_blank(t, ci, &rows);
            if distinct.len() == 1 {
                Ok(distinct[0].clone())
            } else if let Some(def) = args.get(1) {
                eval_dax(def, ctx)
            } else {
                Ok(Value::Null)
            }
        }
        "HASONEVALUE" => {
            let col_expr = args.first().ok_or("HASONEVALUE requiere Tabla[Columna]")?;
            let (t, ci) = resolve_col_expr(col_expr, ctx)?;
            let rows = ctx.table_rows(t);
            Ok(Value::Bool(distinct_non_blank(t, ci, &rows).len() == 1))
        }
        "SUMX" | "AVERAGEX" | "MINX" | "MAXX" | "COUNTX" | "COUNTAX" => {
            if args.len() < 2 {
                return Err(format!("{func} requiere (Tabla, Expresión)"));
            }
            let (t, rows) = resolve_table_and_rows(&args[0], ctx)?;
            let mut vals: Vec<f64> = Vec::new();
            let mut non_blank = 0i64;
            for r in rows {
                let sub_ctx = DaxContext {
                    tables: ctx.tables,
                    measures: ctx.measures,
                    relationships: ctx.relationships,
                    row_ctx: Some((t.name.as_str(), r)),
                    row_filters: ctx.row_filters,
                    vars: ctx.vars,
                };
                let v = eval_dax(&args[1], &sub_ctx)?;
                if !v.is_blank() {
                    non_blank += 1;
                }
                if let Some(n) = v.as_f64() {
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
                "MAXX" => vals.into_iter().reduce(f64::max).map_or(Value::Null, Value::Float),
                "COUNTX" => Value::Int(vals.len() as i64),
                _ => Value::Int(non_blank),
            })
        }
        "RANKX" => {
            if args.len() < 2 {
                return Err("RANKX requiere (Tabla, Expresión)".into());
            }
            let (t, rows) = resolve_table_and_rows(&args[0], ctx)?;
            let current = eval_dax(&args[1], ctx)?;
            let mut scores = Vec::with_capacity(rows.len());
            for r in rows {
                let sub_ctx = DaxContext {
                    tables: ctx.tables,
                    measures: ctx.measures,
                    relationships: ctx.relationships,
                    row_ctx: Some((t.name.as_str(), r)),
                    row_filters: ctx.row_filters,
                    vars: ctx.vars,
                };
                scores.push(eval_dax(&args[1], &sub_ctx)?);
            }
            let higher = scores
                .iter()
                .filter(|v| v.compare(&current) == Ordering::Greater)
                .count();
            Ok(Value::Int(higher as i64 + 1))
        }
        "TOTALYTD" | "TOTALQTD" | "TOTALMTD" => {
            if args.len() < 2 {
                return Err(format!("{func} requiere (Expresión, Tabla[Fecha])"));
            }
            let (dt_t, dt_ci) = resolve_col_expr(&args[1], ctx)?;
            let active_rows = ctx.table_rows(dt_t);
            let Some(max_date) = active_rows
                .iter()
                .filter_map(|&r| as_naive_date(&dt_t.columns[dt_ci].values[r]))
                .max()
            else {
                return Ok(Value::Null);
            };
            let start = match func {
                "TOTALYTD" => NaiveDate::from_ymd_opt(max_date.year(), 1, 1).unwrap_or(max_date),
                "TOTALQTD" => {
                    let qm = ((max_date.month() - 1) / 3) * 3 + 1;
                    NaiveDate::from_ymd_opt(max_date.year(), qm, 1).unwrap_or(max_date)
                }
                _ => NaiveDate::from_ymd_opt(max_date.year(), max_date.month(), 1).unwrap_or(max_date),
            };
            let matching: Vec<usize> = (0..dt_t.row_count())
                .filter(|&r| {
                    as_naive_date(&dt_t.columns[dt_ci].values[r])
                        .is_some_and(|d| d >= start && d <= max_date)
                })
                .collect();
            let mut new_filters: Vec<(String, Vec<usize>)> = ctx
                .row_filters
                .iter()
                .map(|(n, r)| ((*n).to_string(), r.clone()))
                .collect();
            set_and_propagate_filter(dt_t, matching, ctx, &mut new_filters);
            let borrowed: Vec<(&str, Vec<usize>)> =
                new_filters.iter().map(|(n, r)| (n.as_str(), r.clone())).collect();
            let sub_ctx = DaxContext {
                tables: ctx.tables,
                measures: ctx.measures,
                relationships: ctx.relationships,
                row_ctx: ctx.row_ctx,
                row_filters: &borrowed,
                vars: ctx.vars,
            };
            eval_dax(&args[0], &sub_ctx)
        }
        "STARTOFYEAR" | "ENDOFYEAR" => {
            let col_expr = args.first().ok_or_else(|| format!("{func} requiere Tabla[Fecha]"))?;
            let (dt_t, dt_ci) = resolve_col_expr(col_expr, ctx)?;
            let rows = ctx.table_rows(dt_t);
            let dates: Vec<NaiveDate> = rows
                .iter()
                .filter_map(|&r| as_naive_date(&dt_t.columns[dt_ci].values[r]))
                .collect();
            let Some(ref_date) = (if func == "STARTOFYEAR" {
                dates.into_iter().min()
            } else {
                dates.into_iter().max()
            }) else {
                return Ok(Value::Null);
            };
            let out = if func == "STARTOFYEAR" {
                NaiveDate::from_ymd_opt(ref_date.year(), 1, 1)
            } else {
                NaiveDate::from_ymd_opt(ref_date.year(), 12, 31)
            };
            Ok(out.map(Value::Date).unwrap_or(Value::Null))
        }
        "FORMAT" => {
            if args.len() < 2 {
                return Err("FORMAT requiere (valor, formato)".into());
            }
            let val = eval_dax(&args[0], ctx)?;
            let fmt = eval_dax(&args[1], ctx)?.as_text();
            Ok(Value::text(format_dax_value(&val, &fmt)))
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
                vars: ctx.vars,
            };
            eval_dax(&args[0], &sub_ctx)
        }
        "UPPER" | "LOWER" | "TRIM" | "LEN" | "LEFT" | "RIGHT" | "MID" | "SUBSTITUTE"
        | "SEARCH" | "FIND" | "REPT" | "EXACT" | "CONTAINSSTRING" | "CONCATENATE" | "ABS"
        | "ROUND" | "ROUNDUP" | "ROUNDDOWN" | "CEILING" | "FLOOR" | "SQRT" | "POWER" | "MOD"
        | "INT" | "LOG" | "LOG10" | "EXP" | "YEAR" | "MONTH" | "DAY" | "QUARTER" | "WEEKDAY"
        | "DATEDIFF" | "EOMONTH" | "EDATE" => eval_scalar_func(func, args, ctx),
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
        "SEARCH" => {
            let text = args.get(1).map(|e| eval_dax(e, ctx)).transpose()?.unwrap_or(Value::Null).as_text().to_lowercase();
            let needle = a.as_text().to_lowercase();
            match text.find(&needle) {
                Some(idx) => Value::Int(text[..idx].chars().count() as i64 + 1),
                None => Value::Null,
            }
        }
        "FIND" => {
            let text = args.get(1).map(|e| eval_dax(e, ctx)).transpose()?.unwrap_or(Value::Null).as_text();
            let needle = a.as_text();
            match text.find(&needle) {
                Some(idx) => Value::Int(text[..idx].chars().count() as i64 + 1),
                None => Value::Null,
            }
        }
        "REPT" => {
            let n = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(0.0).clamp(0.0, 500.0) as usize;
            Value::text(a.as_text().repeat(n))
        }
        "EXACT" => {
            let b = args.get(1).map(|e| eval_dax(e, ctx)).transpose()?.unwrap_or(Value::Null).as_text();
            Value::Bool(a.as_text() == b)
        }
        "ABS" => Value::Float(a.as_f64().ok_or("ABS requiere un número")?.abs()),
        "ROUND" => {
            let x = a.as_f64().ok_or("ROUND requiere un número")?;
            let d = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
            let f = 10f64.powi(d);
            Value::Float((x * f).round() / f)
        }
        "ROUNDUP" => {
            let x = a.as_f64().ok_or("ROUNDUP requiere un número")?;
            let d = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
            let f = 10f64.powi(d);
            let r = if x >= 0.0 { (x * f).ceil() } else { (x * f).floor() };
            Value::Float(r / f)
        }
        "ROUNDDOWN" => {
            let x = a.as_f64().ok_or("ROUNDDOWN requiere un número")?;
            let d = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
            let f = 10f64.powi(d);
            Value::Float((x * f).trunc() / f)
        }
        "CEILING" => {
            let x = a.as_f64().ok_or("CEILING requiere un número")?;
            let sig = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(1.0);
            if sig == 0.0 { Value::Float(0.0) } else { Value::Float((x / sig).ceil() * sig) }
        }
        "FLOOR" => {
            let x = a.as_f64().ok_or("FLOOR requiere un número")?;
            let sig = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(1.0);
            if sig == 0.0 { Value::Float(0.0) } else { Value::Float((x / sig).floor() * sig) }
        }
        "LOG" => {
            let x = a.as_f64().ok_or("LOG requiere un número")?;
            let base = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(10.0);
            if x <= 0.0 || base <= 0.0 || base == 1.0 {
                return Err("LOG requiere argumento > 0 y base positiva != 1".into());
            }
            Value::Float(x.log(base))
        }
        "LOG10" => {
            let x = a.as_f64().ok_or("LOG10 requiere un número")?;
            if x <= 0.0 {
                return Err("LOG10 requiere argumento > 0".into());
            }
            Value::Float(x.log10())
        }
        "EXP" => Value::Float(a.as_f64().ok_or("EXP requiere un número")?.exp()),
        "EOMONTH" => {
            let d = as_naive_date(&a).ok_or("EOMONTH requiere una fecha")?;
            let m = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
            let shifted = date_add_months(d, m);
            Value::Date(last_day_of_month(shifted.year(), shifted.month()))
        }
        "EDATE" => {
            let d = as_naive_date(&a).ok_or("EDATE requiere una fecha")?;
            let m = args.get(1).and_then(|e| eval_dax(e, ctx).ok()).and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
            Value::Date(date_add_months(d, m))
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

fn distinct_non_blank(table: &Table, ci: usize, rows: &[usize]) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for &r in rows {
        let v = &table.columns[ci].values[r];
        if !v.is_blank() && seen.insert(HashKey(v.clone())) {
            out.push(v.clone());
        }
    }
    out
}

fn as_naive_date(v: &Value) -> Option<NaiveDate> {
    match v {
        Value::Date(d) => Some(*d),
        Value::DateTime(dt) => Some(dt.date()),
        other => match other.clone().convert(DataType::Date) {
            Value::Date(d) => Some(d),
            _ => None,
        },
    }
}

fn last_day_of_month(year: i32, month: u32) -> NaiveDate {
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(ny, nm, 1)
        .and_then(|d| d.pred_opt())
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(year, month, 28).unwrap())
}

fn date_add_months(d: NaiveDate, delta: i32) -> NaiveDate {
    let total = d.year() * 12 + (d.month() as i32 - 1) + delta;
    let year = total.div_euclid(12);
    let month = (total.rem_euclid(12) + 1) as u32;
    let max_day = last_day_of_month(year, month).day();
    NaiveDate::from_ymd_opt(year, month, d.day().min(max_day)).unwrap_or(d)
}

fn format_with_thousands(n: f64, decimals: usize) -> String {
    let abs = n.abs();
    let s = format!("{abs:.decimals$}");
    let (int_part, dec_part) = match s.split_once('.') {
        Some((i, d)) => (i, Some(d)),
        None => (s.as_str(), None),
    };
    let mut with_commas = String::new();
    for (idx, ch) in int_part.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            with_commas.push(',');
        }
        with_commas.push(ch);
    }
    let grouped: String = with_commas.chars().rev().collect();
    let sign = if n < 0.0 { "-" } else { "" };
    match dec_part {
        Some(d) => format!("{sign}{grouped}.{d}"),
        None => format!("{sign}{grouped}"),
    }
}

fn format_dax_value(val: &Value, fmt: &str) -> String {
    if val.is_null() {
        return String::new();
    }
    match fmt {
        "0" => val.as_f64().map(|n| format!("{n:.0}")).unwrap_or_else(|| val.display()),
        "0.0" => val.as_f64().map(|n| format!("{n:.1}")).unwrap_or_else(|| val.display()),
        "0.00" => val.as_f64().map(|n| format!("{n:.2}")).unwrap_or_else(|| val.display()),
        "#,##0" => val.as_f64().map(|n| format_with_thousands(n, 0)).unwrap_or_else(|| val.display()),
        "#,##0.00" => val.as_f64().map(|n| format_with_thousands(n, 2)).unwrap_or_else(|| val.display()),
        "$#,##0.00" => val
            .as_f64()
            .map(|n| {
                let abs = format_with_thousands(n.abs(), 2);
                if n < 0.0 { format!("-${abs}") } else { format!("${abs}") }
            })
            .unwrap_or_else(|| val.display()),
        "0%" => val.as_f64().map(|n| format!("{:.0}%", n * 100.0)).unwrap_or_else(|| val.display()),
        "0.0%" => val.as_f64().map(|n| format!("{:.1}%", n * 100.0)).unwrap_or_else(|| val.display()),
        "yyyy-MM-dd" => as_naive_date(val).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_else(|| val.display()),
        "dd/MM/yyyy" => as_naive_date(val).map(|d| d.format("%d/%m/%Y").to_string()).unwrap_or_else(|| val.display()),
        "yyyy-MM" => as_naive_date(val).map(|d| d.format("%Y-%m").to_string()).unwrap_or_else(|| val.display()),
        "yyyy" => as_naive_date(val).map(|d| d.format("%Y").to_string()).unwrap_or_else(|| val.display()),
        "MMMM" => as_naive_date(val).map(|d| month_name_es(d.month()).to_string()).unwrap_or_else(|| val.display()),
        "MMM" => as_naive_date(val).map(|d| month_name_es(d.month())[..3].to_string()).unwrap_or_else(|| val.display()),
        _ => val.display(),
    }
}

fn month_name_es(m: u32) -> &'static str {
    match m {
        1 => "Enero",
        2 => "Febrero",
        3 => "Marzo",
        4 => "Abril",
        5 => "Mayo",
        6 => "Junio",
        7 => "Julio",
        8 => "Agosto",
        9 => "Septiembre",
        10 => "Octubre",
        11 => "Noviembre",
        _ => "Diciembre",
    }
}

fn resolve_related_rows(target: &Table, ctx: &DaxContext<'_>) -> Result<Vec<usize>, String> {
    let (cur_table, cur_row) = ctx
        .row_ctx
        .ok_or("RELATEDTABLE requiere contexto de fila (columna calculada o iterador)")?;
    if target.name.eq_ignore_ascii_case(cur_table) {
        return Ok(vec![cur_row]);
    }
    let src_t = ctx.find_table(cur_table)?;
    let (src_col, dst_col) = ctx
        .relationships
        .iter()
        .find_map(|rel| {
            if rel.from_table.eq_ignore_ascii_case(cur_table)
                && rel.to_table.eq_ignore_ascii_case(&target.name)
            {
                Some((rel.from_col.as_str(), rel.to_col.as_str()))
            } else if rel.to_table.eq_ignore_ascii_case(cur_table)
                && rel.from_table.eq_ignore_ascii_case(&target.name)
            {
                Some((rel.to_col.as_str(), rel.from_col.as_str()))
            } else {
                None
            }
        })
        .ok_or_else(|| {
            format!(
                "No hay una relación activa entre '{}' y '{}'",
                cur_table, target.name
            )
        })?;
    let src_ci = src_t.require_column(src_col)?;
    let dst_ci = target.require_column(dst_col)?;
    let key = &src_t.columns[src_ci].values[cur_row];
    if key.is_null() {
        return Ok(Vec::new());
    }
    let key_str = key.display();
    Ok((0..target.row_count())
        .filter(|&r| target.columns[dst_ci].values[r].display() == key_str)
        .collect())
}

fn resolve_table_and_rows<'a>(
    expr: &DaxExpr,
    ctx: &DaxContext<'a>,
) -> Result<(&'a Table, Vec<usize>), String> {
    match expr {
        DaxExpr::Ident(n) | DaxExpr::Bracket(n) => {
            let t = ctx.find_table(n)?;
            Ok((t, ctx.table_rows(t)))
        }
        DaxExpr::Call(func, args) if func == "RELATEDTABLE" => {
            let t_expr = args.first().ok_or("RELATEDTABLE requiere una tabla")?;
            let tname = match t_expr {
                DaxExpr::Ident(n) | DaxExpr::Bracket(n) => n.as_str(),
                _ => return Err("RELATEDTABLE espera el nombre de una tabla".into()),
            };
            let t = ctx.find_table(tname)?;
            Ok((t, resolve_related_rows(t, ctx)?))
        }
        DaxExpr::Call(func, args) if func == "ALL" || func == "REMOVEFILTERS" => {
            let t_expr = args.first().ok_or_else(|| format!("{func} requiere una tabla o columna"))?;
            let t = match t_expr {
                DaxExpr::Ident(n) | DaxExpr::Bracket(n) => ctx.find_table(n)?,
                DaxExpr::TableCol(tn, _) => ctx.find_table(tn)?,
                _ => return Err(format!("{func} espera una tabla o columna")),
            };
            Ok((t, (0..t.row_count()).collect()))
        }
        DaxExpr::Call(func, args) if func == "FILTER" => {
            if args.len() < 2 {
                return Err("FILTER requiere (Tabla, Condición)".into());
            }
            let (t, base_rows) = resolve_table_and_rows(&args[0], ctx)?;
            let mut keep = Vec::new();
            for r in base_rows {
                let row_ctx = DaxContext {
                    tables: ctx.tables,
                    measures: ctx.measures,
                    relationships: ctx.relationships,
                    row_ctx: Some((t.name.as_str(), r)),
                    row_filters: ctx.row_filters,
                    vars: ctx.vars,
                };
                if as_bool(&eval_dax(&args[1], &row_ctx)?) {
                    keep.push(r);
                }
            }
            Ok((t, keep))
        }
        _ => Err("Se esperaba el nombre de una tabla, RELATEDTABLE, ALL o FILTER".into()),
    }
}

fn set_filter_slot(filters: &mut Vec<(String, Vec<usize>)>, table_name: &str, rows: Vec<usize>) {
    if let Some((_, slot)) = filters
        .iter_mut()
        .find(|(n, _)| n.eq_ignore_ascii_case(table_name))
    {
        *slot = rows;
    } else {
        filters.push((table_name.to_string(), rows));
    }
}

fn set_and_propagate_filter(
    source_t: &Table,
    rows: Vec<usize>,
    ctx: &DaxContext<'_>,
    filters: &mut Vec<(String, Vec<usize>)>,
) {
    set_filter_slot(filters, &source_t.name, rows);
    for _ in 0..ctx.tables.len().max(1) {
        let mut changed = false;
        for rel in ctx.relationships {
            if rel.from_table == rel.to_table {
                continue;
            }
            let (Some(tf), Some(tt)) = (
                ctx.tables.iter().find(|t| t.name == rel.from_table),
                ctx.tables.iter().find(|t| t.name == rel.to_table),
            ) else {
                continue;
            };
            let (Some(ci_f), Some(ci_t)) = (
                tf.column_index(&rel.from_col),
                tt.column_index(&rel.to_col),
            ) else {
                continue;
            };
            let f_rows = filters
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&tf.name))
                .map(|(_, r)| r.clone())
                .unwrap_or_else(|| (0..tf.row_count()).collect());
            let t_rows = filters
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&tt.name))
                .map(|(_, r)| r.clone())
                .unwrap_or_else(|| (0..tt.row_count()).collect());
            if t_rows.len() < tt.row_count() {
                let allowed: HashSet<String> = t_rows
                    .iter()
                    .map(|&r| tt.columns[ci_t].values[r].display())
                    .collect();
                let nf: Vec<usize> = f_rows
                    .iter()
                    .copied()
                    .filter(|&r| allowed.contains(&tf.columns[ci_f].values[r].display()))
                    .collect();
                if nf.len() < f_rows.len() {
                    set_filter_slot(filters, &tf.name, nf);
                    changed = true;
                }
            }
            let f_rows = filters
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&tf.name))
                .map(|(_, r)| r.clone())
                .unwrap_or_else(|| (0..tf.row_count()).collect());
            if f_rows.len() < tf.row_count() {
                let allowed: HashSet<String> = f_rows
                    .iter()
                    .map(|&r| tf.columns[ci_f].values[r].display())
                    .collect();
                let nt: Vec<usize> = t_rows
                    .iter()
                    .copied()
                    .filter(|&r| allowed.contains(&tt.columns[ci_t].values[r].display()))
                    .collect();
                if nt.len() < t_rows.len() {
                    set_filter_slot(filters, &tt.name, nt);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
}

fn apply_calculate_filter(
    flt: &DaxExpr,
    ctx: &DaxContext<'_>,
    filters: &mut Vec<(String, Vec<usize>)>,
) -> Result<(), String> {
    if let DaxExpr::Call(func, args) = flt {
        match func.as_str() {
            "ALL" | "REMOVEFILTERS" => {
                let arg = args.first().ok_or_else(|| format!("{func} requiere una tabla o columna"))?;
                let t = match arg {
                    DaxExpr::Ident(n) | DaxExpr::Bracket(n) => ctx.find_table(n)?,
                    DaxExpr::TableCol(tn, _) => ctx.find_table(tn)?,
                    _ => return Err(format!("{func} espera una tabla o columna")),
                };
                set_filter_slot(filters, &t.name, (0..t.row_count()).collect());
                return Ok(());
            }
            "ALLEXCEPT" => {
                let arg = args.first().ok_or("ALLEXCEPT requiere una tabla")?;
                let t = match arg {
                    DaxExpr::Ident(n) | DaxExpr::Bracket(n) => ctx.find_table(n)?,
                    _ => return Err("ALLEXCEPT espera una tabla como primer argumento".into()),
                };
                if filters.iter().all(|(n, _)| !n.eq_ignore_ascii_case(&t.name)) {
                    set_filter_slot(filters, &t.name, (0..t.row_count()).collect());
                }
                return Ok(());
            }
            "FILTER" => {
                if args.len() < 2 {
                    return Err("FILTER requiere (Tabla, Condición)".into());
                }
                let (t, base_rows) = resolve_table_and_rows(&args[0], ctx)?;
                let mut keep = Vec::new();
                for r in base_rows {
                    let row_ctx = DaxContext {
                        tables: ctx.tables,
                        measures: ctx.measures,
                        relationships: ctx.relationships,
                        row_ctx: Some((t.name.as_str(), r)),
                        row_filters: ctx.row_filters,
                        vars: ctx.vars,
                    };
                    if as_bool(&eval_dax(&args[1], &row_ctx)?) {
                        keep.push(r);
                    }
                }
                set_and_propagate_filter(t, keep, ctx, filters);
                return Ok(());
            }
            "KEEPFILTERS" => {
                let inner = args.first().ok_or("KEEPFILTERS requiere un filtro")?;
                let DaxExpr::Bin(op, lhs, rhs) = inner else {
                    return Err("KEEPFILTERS requiere Tabla[Col] = valor".into());
                };
                let (t, ci) = resolve_col_expr(lhs, ctx)?;
                let target = eval_dax(rhs, ctx)?;
                let base_rows = filters
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(&t.name))
                    .map(|(_, r)| r.clone())
                    .unwrap_or_else(|| (0..t.row_count()).collect());
                let matching: Vec<usize> = base_rows
                    .into_iter()
                    .filter(|&r| {
                        eval_bin(*op, t.columns[ci].values[r].clone(), target.clone())
                            .map(|v| as_bool(&v))
                            .unwrap_or(false)
                    })
                    .collect();
                set_filter_slot(filters, &t.name, matching);
                return Ok(());
            }
            "SAMEPERIODLASTYEAR" | "DATESYTD" | "PREVIOUSYEAR" | "PREVIOUSMONTH"
            | "PREVIOUSQUARTER" | "DATEADD" => {
                let col_expr = args
                    .first()
                    .ok_or_else(|| format!("{func} requiere Tabla[Fecha]"))?;
                let (dt_t, dt_ci) = resolve_col_expr(col_expr, ctx)?;
                let active_rows = ctx.table_rows(dt_t);
                let active_dates: Vec<NaiveDate> = active_rows
                    .iter()
                    .filter_map(|&r| as_naive_date(&dt_t.columns[dt_ci].values[r]))
                    .collect();
                let (Some(&min_d), Some(&max_d)) = (active_dates.iter().min(), active_dates.iter().max())
                else {
                    set_and_propagate_filter(dt_t, Vec::new(), ctx, filters);
                    return Ok(());
                };
                let matching: Vec<usize> = match func.as_str() {
                    "SAMEPERIODLASTYEAR" => {
                        let start = date_add_months(min_d, -12);
                        let end = date_add_months(max_d, -12);
                        (0..dt_t.row_count())
                            .filter(|&r| {
                                as_naive_date(&dt_t.columns[dt_ci].values[r])
                                    .is_some_and(|d| d >= start && d <= end)
                            })
                            .collect()
                    }
                    "DATEADD" => {
                        let n = args
                            .get(1)
                            .map(|e| eval_dax(e, ctx))
                            .transpose()?
                            .and_then(|v| v.as_f64())
                            .ok_or("DATEADD requiere un desplazamiento numérico")? as i32;
                        let unit = args
                            .get(2)
                            .map(|e| eval_dax(e, ctx))
                            .transpose()?
                            .unwrap_or_else(|| Value::text("DAY"))
                            .as_text()
                            .to_ascii_uppercase();
                        let shift = |d: NaiveDate| match unit.as_str() {
                            "YEAR" => date_add_months(d, n * 12),
                            "QUARTER" => date_add_months(d, n * 3),
                            "MONTH" => date_add_months(d, n),
                            _ => d + chrono::Duration::days(i64::from(n)),
                        };
                        let start = shift(min_d);
                        let end = shift(max_d);
                        (0..dt_t.row_count())
                            .filter(|&r| {
                                as_naive_date(&dt_t.columns[dt_ci].values[r])
                                    .is_some_and(|d| d >= start && d <= end)
                            })
                            .collect()
                    }
                    "DATESYTD" => {
                        let start = NaiveDate::from_ymd_opt(max_d.year(), 1, 1).unwrap_or(max_d);
                        (0..dt_t.row_count())
                            .filter(|&r| {
                                as_naive_date(&dt_t.columns[dt_ci].values[r])
                                    .is_some_and(|d| d >= start && d <= max_d)
                            })
                            .collect()
                    }
                    "PREVIOUSYEAR" => {
                        let py = min_d.year() - 1;
                        (0..dt_t.row_count())
                            .filter(|&r| {
                                as_naive_date(&dt_t.columns[dt_ci].values[r])
                                    .is_some_and(|d| d.year() == py)
                            })
                            .collect()
                    }
                    "PREVIOUSQUARTER" => {
                        let prev = date_add_months(min_d, -3);
                        let pq = (prev.month() - 1) / 3;
                        (0..dt_t.row_count())
                            .filter(|&r| {
                                as_naive_date(&dt_t.columns[dt_ci].values[r])
                                    .is_some_and(|d| d.year() == prev.year() && (d.month() - 1) / 3 == pq)
                            })
                            .collect()
                    }
                    "PREVIOUSMONTH" => {
                        let prev = date_add_months(min_d, -1);
                        (0..dt_t.row_count())
                            .filter(|&r| {
                                as_naive_date(&dt_t.columns[dt_ci].values[r])
                                    .is_some_and(|d| d.year() == prev.year() && d.month() == prev.month())
                            })
                            .collect()
                    }
                    _ => unreachable!(),
                };
                set_and_propagate_filter(dt_t, matching, ctx, filters);
                return Ok(());
            }
            _ => {}
        }
    }
    let DaxExpr::Bin(op, lhs, rhs) = flt else {
        return Err("Filtro no soportado en CALCULATE (use Tabla[Col] = valor, ALL, FILTER o función de tiempo)".into());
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
    set_filter_slot(filters, &t.name, matching);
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
            vars: &[],
        };
        values.push(eval_dax(&expr, &ctx)?);
    }
    let dtype = super::value::native_type(values.iter());
    let final_name = table.unique_name(&col_name);
    table.columns.push(Column::new(final_name.clone(), dtype, values));
    Ok(final_name)
}

/// Evaluates a DAX Calculated Table (`Nombre = CALENDAR(...) | CALENDARAUTO() | SUMMARIZE(...) | VALUES(...) | ROW(...)`).
pub fn eval_calculated_table(
    all_tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    formula: &str,
) -> Result<Table, String> {
    let (table_name, expr_src) = split_assignment(formula)?;
    let expr = parse_dax(&expr_src)?;
    eval_table_expr(all_tables, measures, relationships, &table_name, &expr)
}

fn eval_table_expr(
    all_tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    table_name: &str,
    expr: &DaxExpr,
) -> Result<Table, String> {
    let ctx = DaxContext {
        tables: all_tables,
        measures,
        relationships,
        row_ctx: None,
        row_filters: &[],
        vars: &[],
    };
    if let DaxExpr::Ident(tname) = expr {
        let mut t = ctx.find_table(tname)?.clone();
        t.name = table_name.to_string();
        return Ok(t);
    }
    let DaxExpr::Call(func, args) = expr else {
        return Err("Se esperaba una tabla o función de tabla (CALENDAR, CALENDARAUTO, SUMMARIZE, VALUES, FILTER, TOPN, ROW)".into());
    };
    match func.as_str() {
        "ALL" => {
            let arg = args.first().ok_or("ALL requiere una tabla")?;
            let tname = match arg {
                DaxExpr::Ident(n) | DaxExpr::Bracket(n) => n.as_str(),
                _ => return Err("ALL espera el nombre de una tabla".into()),
            };
            let mut t = ctx.find_table(tname)?.clone();
            t.name = table_name.to_string();
            Ok(t)
        }
        "CALENDARAUTO" => {
            let mut min_y: Option<i32> = None;
            let mut max_y: Option<i32> = None;
            for t in all_tables {
                for c in &t.columns {
                    if matches!(c.dtype, DataType::Date | DataType::DateTime) {
                        for v in &c.values {
                            if let Some(d) = as_naive_date(v) {
                                min_y = Some(min_y.map_or(d.year(), |m| m.min(d.year())));
                                max_y = Some(max_y.map_or(d.year(), |m| m.max(d.year())));
                            }
                        }
                    }
                }
            }
            let cur_y = Local::now().year();
            let y1 = min_y.unwrap_or(cur_y);
            let y2 = max_y.unwrap_or(y1);
            let d1 = NaiveDate::from_ymd_opt(y1, 1, 1).ok_or("Año inicial inválido")?;
            let d2 = NaiveDate::from_ymd_opt(y2, 12, 31).ok_or("Año final inválido")?;
            build_calendar_table(table_name.to_string(), d1, d2)
        }
        "ROW" => {
            if args.is_empty() || args.len() % 2 != 0 {
                return Err("ROW requiere pares (\"Nombre\", expresión)".into());
            }
            let mut cols = Vec::with_capacity(args.len() / 2);
            let mut i = 0;
            while i + 1 < args.len() {
                let col_name = eval_dax(&args[i], &ctx)?.as_text();
                let val = eval_dax(&args[i + 1], &ctx)?;
                let dtype = super::value::native_type(std::iter::once(&val));
                cols.push(Column::new(col_name, dtype, vec![val]));
                i += 2;
            }
            Ok(Table::new(table_name, cols))
        }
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
            build_calendar_table(table_name.to_string(), d1, d2)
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
                        vars: &[],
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
                    vars: &[],
                };
                if as_bool(&eval_dax(&args[1], &row_ctx)?) {
                    keep.push(r);
                }
            }
            let mut out = src_t.take_rows(&keep);
            out.name = table_name.to_string();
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
                        vars: &[],
                    };
                    let v = eval_dax(&args[2], &row_ctx).unwrap_or(Value::Null);
                    (r, v)
                })
                .collect();
            scored.sort_by(|a, b| b.1.compare(&a.1));
            let keep: Vec<usize> = scored.into_iter().take(n).map(|(r, _)| r).collect();
            let mut out = src_t.take_rows(&keep);
            out.name = table_name.to_string();
            Ok(out)
        }
        _ => Err(format!("Función de tabla DAX no soportada: {func}")),
    }
}

fn build_calendar_table(table_name: String, d1: NaiveDate, d2: NaiveDate) -> Result<Table, String> {
    let mut dates = Vec::new();
    let mut years = Vec::new();
    let mut quarters = Vec::new();
    let mut months = Vec::new();
    let mut cur = d1;
    while cur <= d2 && dates.len() < 5000 {
        dates.push(Value::Date(cur));
        years.push(Value::Int(cur.year() as i64));
        quarters.push(Value::Int(((cur.month() - 1) / 3 + 1) as i64));
        months.push(Value::Int(cur.month() as i64));
        match cur.succ_opt() {
            Some(next) if next != cur => cur = next,
            _ => break,
        }
    }
    Ok(Table::new(
        table_name,
        vec![
            Column::new("Date", DataType::Date, dates),
            Column::new("Año", DataType::Integer, years),
            Column::new("Trimestre", DataType::Integer, quarters),
            Column::new("Mes", DataType::Integer, months),
        ],
    ))
}

fn strip_dax_line_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.lines() {
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        let mut in_dq = false;
        let mut in_sq = false;
        while i < chars.len() {
            let c = chars[i];
            if c == '"' && !in_sq {
                in_dq = !in_dq;
                out.push(c);
                i += 1;
            } else if c == '\'' && !in_dq {
                in_sq = !in_sq;
                out.push(c);
                i += 1;
            } else if !in_dq
                && !in_sq
                && ((c == '-' && chars.get(i + 1) == Some(&'-'))
                    || (c == '/' && chars.get(i + 1) == Some(&'/')))
            {
                break;
            } else {
                out.push(c);
                i += 1;
            }
        }
        out.push('\n');
    }
    out
}

fn find_keyword_ci(haystack: &str, kw: &str) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let kw_bytes = kw.as_bytes();
    let mut in_dq = false;
    let mut in_sq = false;
    let mut i = 0;
    while i + kw_bytes.len() <= bytes.len() {
        let b = bytes[i];
        if b == b'"' && !in_sq {
            in_dq = !in_dq;
            i += 1;
            continue;
        }
        if b == b'\'' && !in_dq {
            in_sq = !in_sq;
            i += 1;
            continue;
        }
        if !in_dq && !in_sq && haystack[i..i + kw_bytes.len()].eq_ignore_ascii_case(kw) {
            let before_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_';
            let after_idx = i + kw_bytes.len();
            let after_ok = after_idx == bytes.len()
                || !bytes[after_idx].is_ascii_alphanumeric() && bytes[after_idx] != b'_';
            if before_ok && after_ok {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// Evaluates a DAX query (`[DEFINE MEASURE T[M] = expr ...] EVALUATE <table_expr> [ORDER BY col [ASC|DESC]]`).
pub fn eval_dax_query(
    all_tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    query_text: &str,
) -> Result<Table, String> {
    let cleaned = strip_dax_line_comments(query_text);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return Err("La consulta DAX está vacía.".into());
    }
    let eval_pos = find_keyword_ci(trimmed, "EVALUATE")
        .ok_or("La consulta DAX debe contener una cláusula EVALUATE <tabla o expresión>.")?;

    let mut local_measures = measures.to_vec();
    let header = trimmed[..eval_pos].trim();
    if !header.is_empty() {
        let Some(def_pos) = find_keyword_ci(header, "DEFINE") else {
            return Err("Solo se permite DEFINE antes de EVALUATE.".into());
        };
        let defs = header[def_pos + "DEFINE".len()..].trim();
        let mut segments = Vec::new();
        let mut rest = defs;
        while let Some(mpos) = find_keyword_ci(rest, "MEASURE") {
            let after = rest[mpos + "MEASURE".len()..].trim_start();
            let next_m = find_keyword_ci(after, "MEASURE");
            let seg = match next_m {
                Some(idx) => &after[..idx],
                None => after,
            };
            segments.push(seg.trim());
            match next_m {
                Some(idx) => rest = &after[idx..],
                None => break,
            }
        }
        for seg in segments {
            let (lhs, expr_src) = split_assignment(seg)?;
            let (tname, mname) = if let Some((t, c)) = lhs.split_once('[') {
                (t.trim().trim_matches('\'').to_string(), c.trim_end_matches(']').trim().to_string())
            } else {
                return Err(format!("DEFINE MEASURE inválido '{lhs}' (usa Tabla[Nombre] = expr)."));
            };
            if let Some(existing) = local_measures
                .iter_mut()
                .find(|m| m.name.eq_ignore_ascii_case(&mname))
            {
                existing.table = tname;
                existing.expression = expr_src;
            } else {
                local_measures.push(Measure {
                    table: tname,
                    name: mname,
                    expression: expr_src,
                });
            }
        }
    }

    let body = trimmed[eval_pos + "EVALUATE".len()..].trim();
    let (expr_str, order_clause) = if let Some(ob_pos) = find_keyword_ci(body, "ORDER BY") {
        (body[..ob_pos].trim(), Some(body[ob_pos + "ORDER BY".len()..].trim()))
    } else {
        (body, None)
    };
    if expr_str.is_empty() {
        return Err("Falta la expresión de tabla después de EVALUATE.".into());
    }
    let expr = parse_dax(expr_str)?;
    let mut table = eval_table_expr(all_tables, &local_measures, relationships, "ResultadoDAX", &expr)?;

    if let Some(order) = order_clause {
        if !order.is_empty() {
            let mut parts = order.split_whitespace();
            let raw_col = parts.next().unwrap_or("");
            let desc = parts
                .next()
                .is_some_and(|dir| dir.eq_ignore_ascii_case("DESC"));
            let col_name = if let Some((_, c)) = raw_col.split_once('[') {
                c.trim_end_matches(']').trim()
            } else {
                raw_col.trim_matches(|c| c == '"' || c == '[' || c == ']')
            };
            let ci = table
                .columns
                .iter()
                .position(|c| c.name.eq_ignore_ascii_case(col_name))
                .ok_or_else(|| format!("ORDER BY: no se encontró la columna '{col_name}'."))?;
            let mut idx: Vec<usize> = (0..table.row_count()).collect();
            idx.sort_by(|&a, &b| {
                let ord = table.columns[ci].values[a].compare(&table.columns[ci].values[b]);
                if desc { ord.reverse() } else { ord }
            });
            table = table.take_rows(&idx);
        }
    }
    Ok(table)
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
            vars: &[],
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
        assert_eq!(cal.column_names(), vec!["Date", "Año", "Trimestre", "Mes"]);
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
            vars: &[],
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

    #[test]
    fn evaluates_var_time_intelligence_relatedtable_and_query_view() {
        use crate::data::table::Cardinality;

        let clientes = Table::new(
            "Clientes",
            vec![
                Column::new("Id", DataType::Integer, vec![Value::Int(1), Value::Int(2)]),
                Column::new("Nombre", DataType::Text, vec![Value::text("Ana"), Value::text("Luis")]),
            ],
        );
        let pedidos = Table::new(
            "Pedidos",
            vec![
                Column::new("ClienteId", DataType::Integer, vec![Value::Int(1), Value::Int(1), Value::Int(2)]),
                Column::new(
                    "Fecha",
                    DataType::Date,
                    vec![
                        Value::Date(NaiveDate::from_ymd_opt(2024, 1, 20).unwrap()),
                        Value::Date(NaiveDate::from_ymd_opt(2024, 6, 10).unwrap()),
                        Value::Date(NaiveDate::from_ymd_opt(2025, 1, 20).unwrap()),
                    ],
                ),
                Column::new("Monto", DataType::Decimal, vec![Value::Float(100.0), Value::Float(200.0), Value::Float(50.0)]),
            ],
        );
        let rels = vec![Relationship {
            from_table: "Pedidos".into(),
            from_col: "ClienteId".into(),
            to_table: "Clientes".into(),
            to_col: "Id".into(),
            cardinality: Cardinality::ManyToOne,
        }];
        let tables = vec![clientes, pedidos];
        let ctx = DaxContext {
            tables: &tables,
            measures: &[],
            relationships: &rels,
            row_ctx: None,
            row_filters: &[],
            vars: &[],
        };

        // VAR / RETURN
        let var_res = eval_dax(
            &parse_dax("VAR t = SUM(Pedidos[Monto]) VAR c = COUNTROWS(Pedidos) RETURN t / c").unwrap(),
            &ctx,
        )
        .unwrap();
        assert!((var_res.as_f64().unwrap() - (350.0 / 3.0)).abs() < 1e-6);

        // ALL removes filter
        let rf = [("Pedidos", vec![0usize])];
        let f_ctx = DaxContext {
            tables: &tables,
            measures: &[],
            relationships: &rels,
            row_ctx: None,
            row_filters: &rf,
            vars: &[],
        };
        let all_sum = eval_dax(&parse_dax("CALCULATE(SUM(Pedidos[Monto]), ALL(Pedidos))").unwrap(), &f_ctx).unwrap();
        assert_eq!(all_sum, Value::Float(350.0));

        // CALCULATE + FILTER
        let flt_sum = eval_dax(&parse_dax("CALCULATE(SUM(Pedidos[Monto]), FILTER(Pedidos, Pedidos[Monto] >= 100))").unwrap(), &ctx).unwrap();
        assert_eq!(flt_sum, Value::Float(300.0));

        // TOTALYTD / TOTALMTD
        let ytd = eval_dax(&parse_dax("TOTALYTD(SUM(Pedidos[Monto]), Pedidos[Fecha])").unwrap(), &ctx).unwrap();
        assert_eq!(ytd, Value::Float(50.0));
        let mtd = eval_dax(&parse_dax("TOTALMTD(SUM(Pedidos[Monto]), Pedidos[Fecha])").unwrap(), &ctx).unwrap();
        assert_eq!(mtd, Value::Float(50.0));

        // SAMEPERIODLASTYEAR / DATEADD
        let rf_2025 = [("Pedidos", vec![2usize])];
        let ctx_2025 = DaxContext {
            tables: &tables,
            measures: &[],
            relationships: &rels,
            row_ctx: None,
            row_filters: &rf_2025,
            vars: &[],
        };
        let sply = eval_dax(&parse_dax("CALCULATE(SUM(Pedidos[Monto]), SAMEPERIODLASTYEAR(Pedidos[Fecha]))").unwrap(), &ctx_2025).unwrap();
        assert_eq!(sply, Value::Float(100.0));
        let dadd = eval_dax(&parse_dax("CALCULATE(SUM(Pedidos[Monto]), DATEADD(Pedidos[Fecha], -1, YEAR))").unwrap(), &ctx_2025).unwrap();
        assert_eq!(dadd, Value::Float(100.0));

        // SELECTEDVALUE / HASONEVALUE
        let sv_multi = eval_dax(&parse_dax("SELECTEDVALUE(Pedidos[ClienteId], 99)").unwrap(), &ctx).unwrap();
        assert_eq!(sv_multi, Value::Int(99));
        let hv_one = eval_dax(&parse_dax("HASONEVALUE(Pedidos[ClienteId])").unwrap(), &ctx_2025).unwrap();
        assert_eq!(hv_one, Value::Bool(true));

        // RELATEDTABLE, COUNTX, RANKX, MEDIAN, FORMAT, EOMONTH
        let row_ctx = DaxContext {
            tables: &tables,
            measures: &[],
            relationships: &rels,
            row_ctx: Some(("Clientes", 0)),
            row_filters: &[],
            vars: &[],
        };
        let rt_cnt = eval_dax(&parse_dax("COUNTROWS(RELATEDTABLE(Pedidos))").unwrap(), &row_ctx).unwrap();
        assert_eq!(rt_cnt, Value::Int(2));
        let rt_sum = eval_dax(&parse_dax("SUMX(RELATEDTABLE(Pedidos), Pedidos[Monto])").unwrap(), &row_ctx).unwrap();
        assert_eq!(rt_sum, Value::Float(300.0));
        let cx = eval_dax(&parse_dax("COUNTX(Pedidos, Pedidos[Monto])").unwrap(), &ctx).unwrap();
        assert_eq!(cx, Value::Int(3));
        let rx_ctx = DaxContext {
            tables: &tables,
            measures: &[],
            relationships: &rels,
            row_ctx: Some(("Pedidos", 1)),
            row_filters: &[],
            vars: &[],
        };
        let rk = eval_dax(&parse_dax("RANKX(Pedidos, Pedidos[Monto])").unwrap(), &rx_ctx).unwrap();
        assert_eq!(rk, Value::Int(1));
        let med = eval_dax(&parse_dax("MEDIAN(Pedidos[Monto])").unwrap(), &ctx).unwrap();
        assert_eq!(med, Value::Float(100.0));
        let fmt = eval_dax(&parse_dax("FORMAT(1234.5, \"$#,##0.00\")").unwrap(), &ctx).unwrap();
        assert_eq!(fmt, Value::text("$1,234.50"));
        let eom = eval_dax(&parse_dax("EOMONTH(DATE(2024, 2, 10), 0)").unwrap(), &ctx).unwrap();
        assert_eq!(eom, Value::Date(NaiveDate::from_ymd_opt(2024, 2, 29).unwrap()));

        // CALENDARAUTO
        let cal = eval_calculated_table(&tables, &[], &rels, "Cal = CALENDARAUTO()").unwrap();
        assert_eq!(cal.row_count(), 731); // 2024 (366) + 2025 (365)

        // DAX Query View: DEFINE MEASURE + EVALUATE SUMMARIZE + ORDER BY
        let qres = eval_dax_query(
            &tables,
            &[],
            &rels,
            "DEFINE\n  MEASURE Pedidos[TotalVentas] = SUM(Pedidos[Monto])\nEVALUATE\n  SUMMARIZE(Pedidos, Pedidos[ClienteId], \"Total\", [TotalVentas])\nORDER BY Total DESC",
        )
        .unwrap();
        assert_eq!(qres.row_count(), 2);
        assert_eq!(qres.columns[0].values[0], Value::Int(1));
        assert_eq!(qres.columns[1].values[0], Value::Float(300.0));
    }
}
