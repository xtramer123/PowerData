//! Typed cell values and data types (equivalent to Power Query's primitive types).

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataType {
    Any,
    Text,
    Integer,
    Decimal,
    Boolean,
    Date,
    DateTime,
}

impl DataType {
    pub const ALL: [DataType; 7] = [
        DataType::Decimal,
        DataType::Integer,
        DataType::Text,
        DataType::Boolean,
        DataType::Date,
        DataType::DateTime,
        DataType::Any,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DataType::Any => "Cualquiera",
            DataType::Text => "Texto",
            DataType::Integer => "Número entero",
            DataType::Decimal => "Número decimal",
            DataType::Boolean => "Verdadero/Falso",
            DataType::Date => "Fecha",
            DataType::DateTime => "Fecha/Hora",
        }
    }

    /// Short badge shown in column headers, like Power Query's "ABC" / "123" / "1.2".
    pub fn icon(self) -> &'static str {
        match self {
            DataType::Any => "ABC123",
            DataType::Text => "ABC",
            DataType::Integer => "123",
            DataType::Decimal => "1.2",
            DataType::Boolean => "V/F",
            DataType::Date => "📅",
            DataType::DateTime => "📅🕒",
        }
    }

    pub fn m_name(self) -> &'static str {
        match self {
            DataType::Any => "type any",
            DataType::Text => "type text",
            DataType::Integer => "Int64.Type",
            DataType::Decimal => "type number",
            DataType::Boolean => "type logical",
            DataType::Date => "type date",
            DataType::DateTime => "type datetime",
        }
    }

    #[allow(dead_code)]
    pub fn is_numeric(self) -> bool {
        matches!(self, DataType::Integer | DataType::Decimal)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Text(Arc<str>),
    Int(i64),
    Float(f64),
    Bool(bool),
    Date(NaiveDate),
    DateTime(NaiveDateTime),
    Error(Arc<str>),
}

impl Value {
    pub fn text(s: impl AsRef<str>) -> Value {
        Value::Text(Arc::from(s.as_ref()))
    }

    pub fn error(msg: impl AsRef<str>) -> Value {
        Value::Error(Arc::from(msg.as_ref()))
    }

    /// Creates a value from raw text input: empty strings become null.
    pub fn from_raw(s: &str) -> Value {
        if s.is_empty() {
            Value::Null
        } else {
            Value::text(s)
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    pub fn is_error(&self) -> bool {
        matches!(self, Value::Error(_))
    }

    /// Null or whitespace-only text.
    pub fn is_blank(&self) -> bool {
        match self {
            Value::Null => true,
            Value::Text(s) => s.trim().is_empty(),
            _ => false,
        }
    }

    /// Human readable representation used in grids.
    pub fn display(&self) -> String {
        match self {
            Value::Null => "null".to_string(),
            Value::Text(s) => s.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => format_float(*f),
            Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
            Value::Date(d) => d.format("%d/%m/%Y").to_string(),
            Value::DateTime(dt) => dt.format("%d/%m/%Y %H:%M:%S").to_string(),
            Value::Error(_) => "Error".to_string(),
        }
    }

    /// Text representation used by text operations: null becomes an empty string.
    pub fn as_text(&self) -> String {
        match self {
            Value::Null => String::new(),
            Value::Text(s) => s.to_string(),
            Value::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            Value::Error(e) => e.to_string(),
            other => other.display(),
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            Value::Text(s) => parse_decimal(s),
            _ => None,
        }
    }

    fn type_rank(&self) -> u8 {
        match self {
            Value::Null => 0,
            Value::Bool(_) => 1,
            Value::Int(_) | Value::Float(_) => 2,
            Value::Date(_) | Value::DateTime(_) => 3,
            Value::Text(_) => 4,
            Value::Error(_) => 5,
        }
    }

    /// Total ordering used for sorting, min/max and comparisons.
    /// Nulls sort first, numbers compare numerically across Int/Float.
    pub fn compare(&self, other: &Value) -> Ordering {
        match (self, other) {
            (Value::Int(a), Value::Int(b)) => a.cmp(b),
            (Value::Int(_) | Value::Float(_), Value::Int(_) | Value::Float(_)) => {
                let a = self.as_f64().unwrap_or(0.0);
                let b = other.as_f64().unwrap_or(0.0);
                a.partial_cmp(&b).unwrap_or(Ordering::Equal)
            }
            (Value::Text(a), Value::Text(b)) => a.cmp(b),
            (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
            (Value::Date(a), Value::Date(b)) => a.cmp(b),
            (Value::DateTime(a), Value::DateTime(b)) => a.cmp(b),
            (Value::Date(a), Value::DateTime(b)) => a.and_time(NaiveTime::MIN).cmp(b),
            (Value::DateTime(a), Value::Date(b)) => a.cmp(&b.and_time(NaiveTime::MIN)),
            (Value::Error(a), Value::Error(b)) => a.cmp(b),
            _ => self.type_rank().cmp(&other.type_rank()),
        }
    }

    /// Converts the value to the requested type. Values that cannot be converted
    /// become `Value::Error`, mirroring Power Query's cell-level errors.
    pub fn convert(&self, to: DataType) -> Value {
        if matches!(self, Value::Null | Value::Error(_)) {
            return self.clone();
        }
        if let Value::Text(s) = self {
            if to != DataType::Text && to != DataType::Any && s.trim().is_empty() {
                return Value::Null;
            }
        }
        let fail = || {
            Value::error(format!(
                "No se pudo convertir \"{}\" a {}",
                self.display(),
                to.label()
            ))
        };
        match to {
            DataType::Any => self.clone(),
            DataType::Text => match self {
                Value::Text(_) => self.clone(),
                other => Value::text(other.as_text()),
            },
            DataType::Integer => match self {
                Value::Int(_) => self.clone(),
                Value::Float(f) if f.is_finite() && f.abs() < 9.0e18 => Value::Int(f.round() as i64),
                Value::Bool(b) => Value::Int(*b as i64),
                Value::Text(s) => parse_int(s)
                    .or_else(|| parse_decimal(s).filter(|f| f.abs() < 9.0e18).map(|f| f.round() as i64))
                    .map(Value::Int)
                    .unwrap_or_else(fail),
                Value::Date(d) => Value::Int(date_to_serial(*d)),
                _ => fail(),
            },
            DataType::Decimal => match self {
                Value::Float(_) => self.clone(),
                Value::Date(d) => Value::Float(date_to_serial(*d) as f64),
                Value::DateTime(dt) => Value::Float(datetime_to_serial(*dt)),
                other => other.as_f64().map(Value::Float).unwrap_or_else(fail),
            },
            DataType::Boolean => match self {
                Value::Bool(_) => self.clone(),
                Value::Int(i) => Value::Bool(*i != 0),
                Value::Float(f) => Value::Bool(*f != 0.0),
                Value::Text(s) => parse_bool(s).map(Value::Bool).unwrap_or_else(fail),
                _ => fail(),
            },
            DataType::Date => match self {
                Value::Date(_) => self.clone(),
                Value::DateTime(dt) => Value::Date(dt.date()),
                Value::Int(i) => serial_to_datetime(*i as f64)
                    .map(|dt| Value::Date(dt.date()))
                    .unwrap_or_else(fail),
                Value::Float(f) => serial_to_datetime(*f)
                    .map(|dt| Value::Date(dt.date()))
                    .unwrap_or_else(fail),
                Value::Text(s) => parse_date(s)
                    .or_else(|| parse_datetime(s).map(|dt| dt.date()))
                    .map(Value::Date)
                    .unwrap_or_else(fail),
                _ => fail(),
            },
            DataType::DateTime => match self {
                Value::DateTime(_) => self.clone(),
                Value::Date(d) => Value::DateTime(d.and_time(NaiveTime::MIN)),
                Value::Int(i) => serial_to_datetime(*i as f64)
                    .map(Value::DateTime)
                    .unwrap_or_else(fail),
                Value::Float(f) => serial_to_datetime(*f).map(Value::DateTime).unwrap_or_else(fail),
                Value::Text(s) => parse_datetime(s).map(Value::DateTime).unwrap_or_else(fail),
                _ => fail(),
            },
        }
    }

    /// Native type of this value (used for custom columns).
    pub fn native_type(&self) -> Option<DataType> {
        match self {
            Value::Null | Value::Error(_) => None,
            Value::Text(_) => Some(DataType::Text),
            Value::Int(_) => Some(DataType::Integer),
            Value::Float(_) => Some(DataType::Decimal),
            Value::Bool(_) => Some(DataType::Boolean),
            Value::Date(_) => Some(DataType::Date),
            Value::DateTime(_) => Some(DataType::DateTime),
        }
    }
}

/// Hashable wrapper around values, used for duplicates, grouping and distinct counts.
#[derive(Debug, Clone)]
pub struct HashKey(pub Value);

impl PartialEq for HashKey {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Value::Float(a), Value::Float(b)) => a.to_bits() == b.to_bits() || a == b,
            (a, b) => a == b,
        }
    }
}

impl Eq for HashKey {}

impl Hash for HashKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(&self.0).hash(state);
        match &self.0 {
            Value::Null => {}
            Value::Text(s) | Value::Error(s) => s.hash(state),
            Value::Int(i) => i.hash(state),
            Value::Float(f) => {
                let f = if *f == 0.0 { 0.0 } else { *f };
                f.to_bits().hash(state)
            }
            Value::Bool(b) => b.hash(state),
            Value::Date(d) => d.hash(state),
            Value::DateTime(dt) => dt.hash(state),
        }
    }
}

pub fn format_float(f: f64) -> String {
    if !f.is_finite() {
        return f.to_string();
    }
    if f.fract() == 0.0 && f.abs() < 1e15 {
        return format!("{}", f as i64);
    }
    let s = format!("{:.10}", f);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

pub fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_lowercase().as_str() {
        "true" | "verdadero" | "yes" | "si" | "sí" => Some(true),
        "false" | "falso" | "no" => Some(false),
        _ => None,
    }
}

pub fn parse_int(s: &str) -> Option<i64> {
    let t = s.trim();
    let t = t.strip_prefix('+').unwrap_or(t);
    if t.is_empty() {
        return None;
    }
    t.parse::<i64>().ok()
}

/// Flexible number parser: accepts "1234.5", "1.234,5", "1,234.5", "1234,5",
/// currency symbols and trailing percent signs.
pub fn parse_decimal(s: &str) -> Option<f64> {
    let mut t: String = s
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '$' && *c != '€' && *c != '\u{a0}')
        .collect();
    if t.is_empty() {
        return None;
    }
    let mut percent = false;
    if t.ends_with('%') {
        percent = true;
        t.pop();
    }
    let has_dot = t.contains('.');
    let has_comma = t.contains(',');
    let normalized = match (has_dot, has_comma) {
        (true, true) => {
            if t.rfind(',') > t.rfind('.') {
                t.replace('.', "").replace(',', ".")
            } else {
                t.replace(',', "")
            }
        }
        (false, true) => {
            if t.matches(',').count() == 1 {
                t.replace(',', ".")
            } else {
                t.replace(',', "")
            }
        }
        (true, false) if t.matches('.').count() > 1 => t.replace('.', ""),
        _ => t,
    };
    // Reject things like "inf"/"nan" and stray letters other than exponent.
    if !normalized
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))
    {
        return None;
    }
    let v = normalized.parse::<f64>().ok().filter(|f| f.is_finite())?;
    Some(if percent { v / 100.0 } else { v })
}

const DATE_FORMATS: &[&str] = &["%Y-%m-%d", "%d/%m/%Y", "%d-%m-%Y", "%Y/%m/%d", "%d.%m.%Y"];
const DATETIME_FORMATS: &[&str] = &[
    "%Y-%m-%d %H:%M:%S",
    "%Y-%m-%dT%H:%M:%S",
    "%Y-%m-%d %H:%M:%S%.f",
    "%Y-%m-%dT%H:%M:%S%.f",
    "%Y-%m-%d %H:%M",
    "%Y-%m-%dT%H:%M",
    "%d/%m/%Y %H:%M:%S",
    "%d/%m/%Y %H:%M",
    "%d-%m-%Y %H:%M:%S",
    "%d-%m-%Y %H:%M",
];

pub fn parse_date(s: &str) -> Option<NaiveDate> {
    let t = s.trim();
    if t.len() < 6 {
        return None;
    }
    DATE_FORMATS
        .iter()
        .find_map(|f| NaiveDate::parse_from_str(t, f).ok())
        .filter(|d| (1000..=9999).contains(&d.year()))
}

pub fn parse_datetime(s: &str) -> Option<NaiveDateTime> {
    let t = s.trim();
    let t = t.strip_suffix('Z').unwrap_or(t);
    DATETIME_FORMATS
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(t, f).ok())
        .or_else(|| parse_date(t).map(|d| d.and_time(NaiveTime::MIN)))
        .filter(|dt| (1000..=9999).contains(&dt.year()))
}

fn excel_epoch() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(1899, 12, 30)
        .expect("valid epoch")
        .and_time(NaiveTime::MIN)
}

/// Converts an Excel/OLE serial date number to a datetime.
pub fn serial_to_datetime(serial: f64) -> Option<NaiveDateTime> {
    if !serial.is_finite() || !(0.0..=2_958_465.0).contains(&serial) {
        return None;
    }
    let ms = (serial * 86_400_000.0).round() as i64;
    excel_epoch().checked_add_signed(chrono::Duration::milliseconds(ms))
}

pub fn date_to_serial(d: NaiveDate) -> i64 {
    (d.and_time(NaiveTime::MIN) - excel_epoch()).num_days()
}

pub fn datetime_to_serial(dt: NaiveDateTime) -> f64 {
    (dt - excel_epoch()).num_milliseconds() as f64 / 86_400_000.0
}

pub fn is_midnight(dt: &NaiveDateTime) -> bool {
    dt.hour() == 0 && dt.minute() == 0 && dt.second() == 0 && dt.nanosecond() == 0
}

const C_BOOL: u8 = 1;
const C_INT: u8 = 2;
const C_DEC: u8 = 4;
const C_DATE: u8 = 8;
const C_DATETIME: u8 = 16;

fn candidates(v: &Value) -> Option<u8> {
    Some(match v {
        Value::Null | Value::Error(_) => return None,
        Value::Text(s) => {
            let t = s.trim();
            if t.is_empty() {
                return None;
            }
            let mut m = 0;
            if parse_bool(t).is_some() {
                m |= C_BOOL;
            }
            if parse_int(t).is_some() {
                m |= C_INT | C_DEC;
            } else if parse_decimal(t).is_some() {
                m |= C_DEC;
            }
            if parse_date(t).is_some() {
                m |= C_DATE | C_DATETIME;
            } else if parse_datetime(t).is_some() {
                m |= C_DATETIME;
            }
            m
        }
        Value::Int(_) => C_INT | C_DEC,
        Value::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 9.0e15 {
                C_INT | C_DEC
            } else {
                C_DEC
            }
        }
        Value::Bool(_) => C_BOOL,
        Value::Date(_) => C_DATE | C_DATETIME,
        Value::DateTime(dt) => {
            if is_midnight(dt) {
                C_DATE | C_DATETIME
            } else {
                C_DATETIME
            }
        }
    })
}

/// Detects the most specific type that fits all non-null values (sampled),
/// like Power Query's "Detect data type".
pub fn infer_type<'a>(values: impl Iterator<Item = &'a Value>) -> DataType {
    let mut mask: u8 = C_BOOL | C_INT | C_DEC | C_DATE | C_DATETIME;
    let mut seen = 0usize;
    for v in values {
        if let Some(c) = candidates(v) {
            mask &= c;
            seen += 1;
            if mask == 0 || seen >= 2000 {
                break;
            }
        }
    }
    if seen == 0 || mask == 0 {
        return DataType::Text;
    }
    if mask & C_BOOL != 0 {
        DataType::Boolean
    } else if mask & C_INT != 0 {
        DataType::Integer
    } else if mask & C_DEC != 0 {
        DataType::Decimal
    } else if mask & C_DATE != 0 {
        DataType::Date
    } else {
        DataType::DateTime
    }
}

/// Type derived from native value variants (no text parsing).
pub fn native_type<'a>(values: impl Iterator<Item = &'a Value>) -> DataType {
    let mut result: Option<DataType> = None;
    for v in values {
        let Some(t) = v.native_type() else { continue };
        result = Some(match (result, t) {
            (None, t) => t,
            (Some(a), b) if a == b => a,
            (Some(DataType::Integer), DataType::Decimal) | (Some(DataType::Decimal), DataType::Integer) => {
                DataType::Decimal
            }
            (Some(DataType::Date), DataType::DateTime) | (Some(DataType::DateTime), DataType::Date) => {
                DataType::DateTime
            }
            _ => return DataType::Any,
        });
    }
    result.unwrap_or(DataType::Any)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numbers_in_multiple_locales() {
        assert_eq!(parse_decimal("1234.5"), Some(1234.5));
        assert_eq!(parse_decimal("1.234,5"), Some(1234.5));
        assert_eq!(parse_decimal("1,234.5"), Some(1234.5));
        assert_eq!(parse_decimal("12,5"), Some(12.5));
        assert_eq!(parse_decimal("$ 1,000,000"), Some(1_000_000.0));
        assert_eq!(parse_decimal("15%"), Some(0.15));
        assert_eq!(parse_decimal("abc"), None);
        assert_eq!(parse_decimal("inf"), None);
    }

    #[test]
    fn infers_column_types() {
        let ints = [Value::text("1"), Value::Null, Value::text("42")];
        assert_eq!(infer_type(ints.iter()), DataType::Integer);
        let decs = [Value::text("1"), Value::text("4,5")];
        assert_eq!(infer_type(decs.iter()), DataType::Decimal);
        let dates = [Value::text("2024-01-31"), Value::text("15/02/2024")];
        assert_eq!(infer_type(dates.iter()), DataType::Date);
        let mixed = [Value::text("1"), Value::text("hola")];
        assert_eq!(infer_type(mixed.iter()), DataType::Text);
        let bools = [Value::text("true"), Value::text("FALSO")];
        assert_eq!(infer_type(bools.iter()), DataType::Boolean);
    }

    #[test]
    fn converts_values() {
        assert_eq!(Value::text("12").convert(DataType::Integer), Value::Int(12));
        assert_eq!(Value::text(" ").convert(DataType::Integer), Value::Null);
        assert!(Value::text("x").convert(DataType::Decimal).is_error());
        assert_eq!(
            Value::Float(45292.0).convert(DataType::Date),
            Value::Date(NaiveDate::from_ymd_opt(2024, 1, 1).unwrap())
        );
    }
}
