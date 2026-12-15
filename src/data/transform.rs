//! Transformation steps (Power Query "Applied steps").

use super::expr;
use super::table::{unique_name, Column, Table};
use super::value::{infer_type, native_type, DataType, HashKey, Value};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterOp {
    Equals,
    NotEquals,
    Contains,
    NotContains,
    BeginsWith,
    EndsWith,
    GreaterThan,
    GreaterOrEqual,
    LessThan,
    LessOrEqual,
    IsNull,
    IsNotNull,
}

impl FilterOp {
    pub const ALL: [FilterOp; 12] = [
        FilterOp::Equals,
        FilterOp::NotEquals,
        FilterOp::Contains,
        FilterOp::NotContains,
        FilterOp::BeginsWith,
        FilterOp::EndsWith,
        FilterOp::GreaterThan,
        FilterOp::GreaterOrEqual,
        FilterOp::LessThan,
        FilterOp::LessOrEqual,
        FilterOp::IsNull,
        FilterOp::IsNotNull,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FilterOp::Equals => "es igual a",
            FilterOp::NotEquals => "no es igual a",
            FilterOp::Contains => "contiene",
            FilterOp::NotContains => "no contiene",
            FilterOp::BeginsWith => "comienza por",
            FilterOp::EndsWith => "termina con",
            FilterOp::GreaterThan => "es mayor que",
            FilterOp::GreaterOrEqual => "es mayor o igual que",
            FilterOp::LessThan => "es menor que",
            FilterOp::LessOrEqual => "es menor o igual que",
            FilterOp::IsNull => "está vacío (null)",
            FilterOp::IsNotNull => "no está vacío",
        }
    }

    pub fn needs_value(self) -> bool {
        !matches!(self, FilterOp::IsNull | FilterOp::IsNotNull)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextOp {
    Trim,
    Upper,
    Lower,
    Capitalize,
}

impl TextOp {
    pub const ALL: [TextOp; 4] = [TextOp::Lower, TextOp::Upper, TextOp::Capitalize, TextOp::Trim];

    pub fn label(self) -> &'static str {
        match self {
            TextOp::Trim => "Recortar",
            TextOp::Upper => "MAYÚSCULAS",
            TextOp::Lower => "minúsculas",
            TextOp::Capitalize => "Poner En Mayúsculas Cada Palabra",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggOp {
    CountRows,
    CountDistinct,
    Sum,
    Average,
    Min,
    Max,
}

impl AggOp {
    pub const ALL: [AggOp; 6] = [
        AggOp::Sum,
        AggOp::Average,
        AggOp::Min,
        AggOp::Max,
        AggOp::CountRows,
        AggOp::CountDistinct,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AggOp::CountRows => "Recuento de filas",
            AggOp::CountDistinct => "Recuento de filas distintas",
            AggOp::Sum => "Suma",
            AggOp::Average => "Promedio",
            AggOp::Min => "Mínimo",
            AggOp::Max => "Máximo",
        }
    }

    pub fn needs_column(self) -> bool {
        !matches!(self, AggOp::CountRows)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Aggregation {
    pub name: String,
    pub op: AggOp,
    pub column: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    PromoteHeaders,
    DemoteHeaders,
    ChangeTypes(Vec<(String, DataType)>),
    RenameColumn { from: String, to: String },
    RemoveColumns(Vec<String>),
    #[allow(dead_code)]
    KeepColumns(Vec<String>),
    DuplicateColumn(String),
    FilterRows { column: String, op: FilterOp, value: String },
    Sort { column: String, descending: bool },
    RemoveDuplicates(Vec<String>),
    RemoveBlankRows,
    RemoveErrors(Vec<String>),
    KeepTopRows(usize),
    RemoveTopRows(usize),
    ReplaceValues { column: String, find: String, replace: String },
    TextTransform { column: String, op: TextOp },
    SplitColumn { column: String, delimiter: String },
    FillDown(String),
    AddIndexColumn { name: String, start: i64 },
    AddCustomColumn { name: String, expression: String },
    GroupBy { keys: Vec<String>, aggregations: Vec<Aggregation> },
}

fn quote_list(cols: &[String]) -> String {
    cols.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ")
}

impl Step {
    /// Name shown in the "Applied steps" list (same wording as Power Query in Spanish).
    pub fn label(&self) -> String {
        match self {
            Step::PromoteHeaders => "Encabezados promovidos".into(),
            Step::DemoteHeaders => "Encabezados degradados".into(),
            Step::ChangeTypes(_) => "Tipo cambiado".into(),
            Step::RenameColumn { .. } => "Columnas con nombre cambiado".into(),
            Step::RemoveColumns(_) => "Columnas quitadas".into(),
            Step::KeepColumns(_) => "Otras columnas quitadas".into(),
            Step::DuplicateColumn(_) => "Columna duplicada".into(),
            Step::FilterRows { .. } => "Filas filtradas".into(),
            Step::Sort { .. } => "Filas ordenadas".into(),
            Step::RemoveDuplicates(_) => "Duplicados quitados".into(),
            Step::RemoveBlankRows => "Filas en blanco quitadas".into(),
            Step::RemoveErrors(_) => "Errores quitados".into(),
            Step::KeepTopRows(_) => "Filas superiores mantenidas".into(),
            Step::RemoveTopRows(_) => "Filas superiores quitadas".into(),
            Step::ReplaceValues { .. } => "Valor reemplazado".into(),
            Step::TextTransform { op, .. } => match op {
                TextOp::Trim => "Texto recortado".into(),
                TextOp::Upper => "Texto en mayúsculas".into(),
                TextOp::Lower => "Texto en minúsculas".into(),
                TextOp::Capitalize => "Cada palabra en mayúscula".into(),
            },
            Step::SplitColumn { .. } => "Dividir columna por delimitador".into(),
            Step::FillDown(_) => "Rellenado hacia abajo".into(),
            Step::AddIndexColumn { .. } => "Índice agregado".into(),
            Step::AddCustomColumn { name, .. } => format!("Personalizada agregada ({name})"),
            Step::GroupBy { .. } => "Filas agrupadas".into(),
        }
    }

    /// M-like formula shown in the formula bar.
    pub fn m_code(&self, prev: &str) -> String {
        let p = format!("#\"{prev}\"");
        match self {
            Step::PromoteHeaders => format!("= Table.PromoteHeaders({p}, [PromoteAllScalars=true])"),
            Step::DemoteHeaders => format!("= Table.DemoteHeaders({p})"),
            Step::ChangeTypes(list) => {
                let items: Vec<String> = list
                    .iter()
                    .map(|(c, t)| format!("{{\"{c}\", {}}}", t.m_name()))
                    .collect();
                format!("= Table.TransformColumnTypes({p}, {{{}}})", items.join(", "))
            }
            Step::RenameColumn { from, to } => {
                format!("= Table.RenameColumns({p}, {{{{\"{from}\", \"{to}\"}}}})")
            }
            Step::RemoveColumns(c) => format!("= Table.RemoveColumns({p}, {{{}}})", quote_list(c)),
            Step::KeepColumns(c) => format!("= Table.SelectColumns({p}, {{{}}})", quote_list(c)),
            Step::DuplicateColumn(c) => {
                format!("= Table.DuplicateColumn({p}, \"{c}\", \"{c} - Copia\")")
            }
            Step::FilterRows { column, op, value } => {
                let cond = match op {
                    FilterOp::Equals => format!("[{column}] = \"{value}\""),
                    FilterOp::NotEquals => format!("[{column}] <> \"{value}\""),
                    FilterOp::Contains => format!("Text.Contains([{column}], \"{value}\")"),
                    FilterOp::NotContains => format!("not Text.Contains([{column}], \"{value}\")"),
                    FilterOp::BeginsWith => format!("Text.StartsWith([{column}], \"{value}\")"),
                    FilterOp::EndsWith => format!("Text.EndsWith([{column}], \"{value}\")"),
                    FilterOp::GreaterThan => format!("[{column}] > {value}"),
                    FilterOp::GreaterOrEqual => format!("[{column}] >= {value}"),
                    FilterOp::LessThan => format!("[{column}] < {value}"),
                    FilterOp::LessOrEqual => format!("[{column}] <= {value}"),
                    FilterOp::IsNull => format!("[{column}] = null"),
                    FilterOp::IsNotNull => format!("[{column}] <> null"),
                };
                format!("= Table.SelectRows({p}, each {cond})")
            }
            Step::Sort { column, descending } => format!(
                "= Table.Sort({p}, {{{{\"{column}\", Order.{}}}}})",
                if *descending { "Descending" } else { "Ascending" }
            ),
            Step::RemoveDuplicates(c) if c.is_empty() => format!("= Table.Distinct({p})"),
            Step::RemoveDuplicates(c) => format!("= Table.Distinct({p}, {{{}}})", quote_list(c)),
            Step::RemoveBlankRows => format!(
                "= Table.SelectRows({p}, each not List.IsEmpty(List.RemoveMatchingItems(Record.FieldValues(_), {{\"\", null}})))"
            ),
            Step::RemoveErrors(c) => format!("= Table.RemoveRowsWithErrors({p}, {{{}}})", quote_list(c)),
            Step::KeepTopRows(n) => format!("= Table.FirstN({p}, {n})"),
            Step::RemoveTopRows(n) => format!("= Table.Skip({p}, {n})"),
            Step::ReplaceValues { column, find, replace } => format!(
                "= Table.ReplaceValue({p}, \"{find}\", \"{replace}\", Replacer.ReplaceText, {{\"{column}\"}})"
            ),
            Step::TextTransform { column, op } => {
                let f = match op {
                    TextOp::Trim => "Text.Trim",
                    TextOp::Upper => "Text.Upper",
                    TextOp::Lower => "Text.Lower",
                    TextOp::Capitalize => "Text.Proper",
                };
                format!("= Table.TransformColumns({p}, {{{{\"{column}\", {f}, type text}}}})")
            }
            Step::SplitColumn { column, delimiter } => format!(
                "= Table.SplitColumn({p}, \"{column}\", Splitter.SplitTextByDelimiter(\"{delimiter}\"))"
            ),
            Step::FillDown(c) => format!("= Table.FillDown({p}, {{\"{c}\"}})"),
            Step::AddIndexColumn { name, start } => {
                format!("= Table.AddIndexColumn({p}, \"{name}\", {start}, 1, Int64.Type)")
            }
            Step::AddCustomColumn { name, expression } => {
                format!("= Table.AddColumn({p}, \"{name}\", each {expression})")
            }
            Step::GroupBy { keys, aggregations } => {
                let aggs: Vec<String> = aggregations
                    .iter()
                    .map(|a| match a.op {
                        AggOp::CountRows => format!("{{\"{}\", each Table.RowCount(_)}}", a.name),
                        AggOp::CountDistinct => format!(
                            "{{\"{}\", each List.Count(List.Distinct([{}]))}}",
                            a.name, a.column
                        ),
                        AggOp::Sum => format!("{{\"{}\", each List.Sum([{}])}}", a.name, a.column),
                        AggOp::Average => format!("{{\"{}\", each List.Average([{}])}}", a.name, a.column),
                        AggOp::Min => format!("{{\"{}\", each List.Min([{}])}}", a.name, a.column),
                        AggOp::Max => format!("{{\"{}\", each List.Max([{}])}}", a.name, a.column),
                    })
                    .collect();
                format!("= Table.Group({p}, {{{}}}, {{{}}})", quote_list(keys), aggs.join(", "))
            }
        }
    }

    pub fn apply(&self, t: &Table) -> Result<Table, String> {
        match self {
            Step::PromoteHeaders => promote_headers(t),
            Step::DemoteHeaders => Ok(demote_headers(t)),
            Step::ChangeTypes(list) => {
                let mut out = t.clone();
                for (name, dtype) in list {
                    let i = out.require_column(name)?;
                    let col = &mut out.columns[i];
                    col.values = col.values.iter().map(|v| v.convert(*dtype)).collect();
                    col.dtype = *dtype;
                }
                Ok(out)
            }
            Step::RenameColumn { from, to } => {
                let i = t.require_column(from)?;
                if from != to && t.column_index(to).is_some() {
                    return Err(format!("Ya existe una columna llamada \"{to}\"."));
                }
                if to.trim().is_empty() {
                    return Err("El nuevo nombre no puede estar vacío.".into());
                }
                let mut out = t.clone();
                out.columns[i].name = to.clone();
                Ok(out)
            }
            Step::RemoveColumns(names) => {
                for n in names {
                    t.require_column(n)?;
                }
                let mut out = t.clone();
                out.columns.retain(|c| !names.contains(&c.name));
                Ok(out)
            }
            Step::KeepColumns(names) => {
                let mut cols = Vec::with_capacity(names.len());
                for n in names {
                    cols.push(t.columns[t.require_column(n)?].clone());
                }
                Ok(Table::new(t.name.clone(), cols))
            }
            Step::DuplicateColumn(name) => {
                let i = t.require_column(name)?;
                let mut out = t.clone();
                let mut copy = t.columns[i].clone();
                copy.name = t.unique_name(&format!("{name} - Copia"));
                out.columns.push(copy);
                Ok(out)
            }
            Step::FilterRows { column, op, value } => filter_rows(t, column, *op, value),
            Step::Sort { column, descending } => {
                let col = &t.columns[t.require_column(column)?];
                let mut idx: Vec<usize> = (0..t.row_count()).collect();
                idx.sort_by(|&a, &b| {
                    let o = col.values[a].compare(&col.values[b]);
                    if *descending {
                        o.reverse()
                    } else {
                        o
                    }
                });
                Ok(t.take_rows(&idx))
            }
            Step::RemoveDuplicates(names) => {
                let cols: Vec<usize> = if names.is_empty() {
                    (0..t.column_count()).collect()
                } else {
                    names.iter().map(|n| t.require_column(n)).collect::<Result<_, _>>()?
                };
                let mut seen = HashSet::new();
                let idx: Vec<usize> = (0..t.row_count())
                    .filter(|&r| {
                        let key: Vec<HashKey> =
                            cols.iter().map(|&c| HashKey(t.columns[c].values[r].clone())).collect();
                        seen.insert(key)
                    })
                    .collect();
                Ok(t.take_rows(&idx))
            }
            Step::RemoveBlankRows => {
                let idx: Vec<usize> = (0..t.row_count())
                    .filter(|&r| !t.columns.iter().all(|c| c.values[r].is_blank()))
                    .collect();
                Ok(t.take_rows(&idx))
            }
            Step::RemoveErrors(names) => {
                let cols: Vec<usize> = if names.is_empty() {
                    (0..t.column_count()).collect()
                } else {
                    names.iter().map(|n| t.require_column(n)).collect::<Result<_, _>>()?
                };
                let idx: Vec<usize> = (0..t.row_count())
                    .filter(|&r| !cols.iter().any(|&c| t.columns[c].values[r].is_error()))
                    .collect();
                Ok(t.take_rows(&idx))
            }
            Step::KeepTopRows(n) => Ok(t.head(*n)),
            Step::RemoveTopRows(n) => {
                let idx: Vec<usize> = (*n.min(&t.row_count())..t.row_count()).collect();
                Ok(t.take_rows(&idx))
            }
            Step::ReplaceValues { column, find, replace } => {
                let i = t.require_column(column)?;
                let mut out = t.clone();
                let col = &mut out.columns[i];
                let dtype = col.dtype;
                let matches_null = find.is_empty() || find.eq_ignore_ascii_case("null");
                for v in col.values.iter_mut() {
                    let new = match &*v {
                        Value::Null if matches_null => Some(Value::text(replace).convert(dtype)),
                        Value::Text(s) if !find.is_empty() && s.contains(find.as_str()) => {
                            Some(Value::text(s.replace(find.as_str(), replace)))
                        }
                        Value::Text(_) | Value::Null | Value::Error(_) => None,
                        other if other.display() == *find => Some(Value::text(replace).convert(dtype)),
                        _ => None,
                    };
                    if let Some(n) = new {
                        *v = n;
                    }
                }
                Ok(out)
            }
            Step::TextTransform { column, op } => {
                let i = t.require_column(column)?;
                let mut out = t.clone();
                for v in out.columns[i].values.iter_mut() {
                    if let Value::Text(s) = v {
                        let n = match op {
                            TextOp::Trim => s.trim().to_string(),
                            TextOp::Upper => s.to_uppercase(),
                            TextOp::Lower => s.to_lowercase(),
                            TextOp::Capitalize => capitalize_words(s),
                        };
                        *v = Value::text(n);
                    }
                }
                Ok(out)
            }
            Step::SplitColumn { column, delimiter } => split_column(t, column, delimiter),
            Step::FillDown(column) => {
                let i = t.require_column(column)?;
                let mut out = t.clone();
                let mut last = Value::Null;
                for v in out.columns[i].values.iter_mut() {
                    if v.is_null() {
                        *v = last.clone();
                    } else {
                        last = v.clone();
                    }
                }
                Ok(out)
            }
            Step::AddIndexColumn { name, start } => {
                let mut out = t.clone();
                let values = (0..t.row_count()).map(|i| Value::Int(start + i as i64)).collect();
                out.columns.push(Column::new(t.unique_name(name), DataType::Integer, values));
                Ok(out)
            }
            Step::AddCustomColumn { name, expression } => add_custom_column(t, name, expression),
            Step::GroupBy { keys, aggregations } => group_by(t, keys, aggregations),
        }
    }
}

fn promote_headers(t: &Table) -> Result<Table, String> {
    if t.row_count() == 0 {
        return Err("La tabla no tiene filas para usar como encabezados.".into());
    }
    let mut out = Table::new(t.name.clone(), Vec::with_capacity(t.column_count()));
    for (i, c) in t.columns.iter().enumerate() {
        let raw = c.values[0].as_text().trim().to_string();
        let base = if raw.is_empty() { format!("Column{}", i + 1) } else { raw };
        let name = unique_name(&base, |n| out.column_index(n).is_some());
        out.columns.push(Column::new(name, DataType::Any, c.values[1..].to_vec()));
    }
    Ok(out)
}

fn demote_headers(t: &Table) -> Table {
    let columns = t
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let mut values = Vec::with_capacity(c.values.len() + 1);
            values.push(Value::text(&c.name));
            values.extend(c.values.iter().cloned());
            Column::new(format!("Column{}", i + 1), DataType::Any, values)
        })
        .collect();
    Table::new(t.name.clone(), columns)
}

fn filter_rows(t: &Table, column: &str, op: FilterOp, value: &str) -> Result<Table, String> {
    let col = &t.columns[t.require_column(column)?];
    let textual = matches!(col.dtype, DataType::Text | DataType::Any);
    let target = if textual {
        Value::text(value)
    } else {
        match Value::text(value).convert(col.dtype) {
            Value::Error(_) if op.needs_value() && !matches!(op, FilterOp::Contains | FilterOp::NotContains | FilterOp::BeginsWith | FilterOp::EndsWith) => {
                return Err(format!(
                    "El valor \"{value}\" no es válido para una columna de tipo {}.",
                    col.dtype.label()
                ))
            }
            v => v,
        }
    };
    let needle = value.to_lowercase();
    let keep = |v: &Value| -> bool {
        match op {
            FilterOp::IsNull => v.is_null(),
            FilterOp::IsNotNull => !v.is_null(),
            FilterOp::Equals | FilterOp::NotEquals => {
                let eq = if v.is_null() {
                    false
                } else if textual {
                    v.as_text() == value
                } else {
                    v.compare(&target) == Ordering::Equal
                };
                eq == (op == FilterOp::Equals)
            }
            FilterOp::Contains | FilterOp::NotContains | FilterOp::BeginsWith | FilterOp::EndsWith => {
                if v.is_null() {
                    return op == FilterOp::NotContains;
                }
                let s = v.as_text().to_lowercase();
                match op {
                    FilterOp::Contains => s.contains(&needle),
                    FilterOp::NotContains => !s.contains(&needle),
                    FilterOp::BeginsWith => s.starts_with(&needle),
                    _ => s.ends_with(&needle),
                }
            }
            FilterOp::GreaterThan | FilterOp::GreaterOrEqual | FilterOp::LessThan | FilterOp::LessOrEqual => {
                if v.is_null() || v.is_error() {
                    return false;
                }
                let ord = match (textual, v.as_f64(), target.as_f64()) {
                    (true, Some(a), Some(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
                    _ => v.compare(&target),
                };
                match op {
                    FilterOp::GreaterThan => ord == Ordering::Greater,
                    FilterOp::GreaterOrEqual => ord != Ordering::Less,
                    FilterOp::LessThan => ord == Ordering::Less,
                    _ => ord != Ordering::Greater,
                }
            }
        }
    };
    let idx: Vec<usize> = (0..t.row_count()).filter(|&r| keep(&col.values[r])).collect();
    Ok(t.take_rows(&idx))
}

fn capitalize_words(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut new_word = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            if new_word {
                out.extend(ch.to_uppercase());
            } else {
                out.extend(ch.to_lowercase());
            }
            new_word = false;
        } else {
            out.push(ch);
            new_word = true;
        }
    }
    out
}

fn split_column(t: &Table, column: &str, delimiter: &str) -> Result<Table, String> {
    if delimiter.is_empty() {
        return Err("El delimitador no puede estar vacío.".into());
    }
    let i = t.require_column(column)?;
    let parts: Vec<Vec<String>> = t.columns[i]
        .values
        .iter()
        .map(|v| {
            if v.is_null() {
                vec![]
            } else {
                v.as_text().split(delimiter).map(|s| s.to_string()).collect()
            }
        })
        .collect();
    let n = parts.iter().map(|p| p.len()).max().unwrap_or(1).max(1);
    let mut new_cols = Vec::with_capacity(n);
    for k in 0..n {
        let values: Vec<Value> = parts
            .iter()
            .map(|p| p.get(k).map(|s| Value::from_raw(s)).unwrap_or(Value::Null))
            .collect();
        let name = unique_name(&format!("{column}.{}", k + 1), |nm| {
            nm != column && t.column_index(nm).is_some()
        });
        let dtype = infer_type(values.iter());
        let values = values.iter().map(|v| v.convert(dtype)).collect();
        new_cols.push(Column::new(name, dtype, values));
    }
    let mut out = t.clone();
    out.columns.splice(i..=i, new_cols);
    Ok(out)
}

fn add_custom_column(t: &Table, name: &str, expression: &str) -> Result<Table, String> {
    if name.trim().is_empty() {
        return Err("El nombre de la columna no puede estar vacío.".into());
    }
    let e = expr::parse(expression).map_err(|err| format!("Expression.SyntaxError: {err}"))?;
    let mut refs = Vec::new();
    e.columns(&mut refs);
    let mut ref_idx: HashMap<String, usize> = HashMap::new();
    for r in refs {
        let i = t
            .column_index(&r)
            .ok_or_else(|| format!("Expression.Error: No se encontró la columna [{r}]."))?;
        ref_idx.insert(r, i);
    }
    let values: Vec<Value> = (0..t.row_count())
        .map(|row| {
            let get = |c: &str| {
                ref_idx
                    .get(c)
                    .map(|&i| t.columns[i].values[row].clone())
                    .unwrap_or(Value::Null)
            };
            e.eval(&get).unwrap_or_else(Value::error)
        })
        .collect();
    let dtype = native_type(values.iter());
    let mut out = t.clone();
    out.columns.push(Column::new(t.unique_name(name.trim()), dtype, values));
    Ok(out)
}

fn group_by(t: &Table, keys: &[String], aggs: &[Aggregation]) -> Result<Table, String> {
    if keys.is_empty() {
        return Err("Seleccione al menos una columna para agrupar.".into());
    }
    let key_idx: Vec<usize> = keys.iter().map(|k| t.require_column(k)).collect::<Result<_, _>>()?;
    let mut agg_idx = Vec::with_capacity(aggs.len());
    for a in aggs {
        agg_idx.push(if a.op.needs_column() {
            Some(t.require_column(&a.column)?)
        } else {
            None
        });
    }

    let mut group_of: HashMap<Vec<HashKey>, usize> = HashMap::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut first_rows: Vec<usize> = Vec::new();
    for r in 0..t.row_count() {
        let key: Vec<HashKey> = key_idx.iter().map(|&c| HashKey(t.columns[c].values[r].clone())).collect();
        let g = *group_of.entry(key).or_insert_with(|| {
            groups.push(Vec::new());
            first_rows.push(r);
            groups.len() - 1
        });
        groups[g].push(r);
    }

    let mut out = Table::new(t.name.clone(), Vec::new());
    for &c in &key_idx {
        let src = &t.columns[c];
        out.columns.push(Column::new(
            src.name.clone(),
            src.dtype,
            first_rows.iter().map(|&r| src.values[r].clone()).collect(),
        ));
    }
    for (a, idx) in aggs.iter().zip(agg_idx) {
        let src = idx.map(|i| &t.columns[i]);
        let mut values = Vec::with_capacity(groups.len());
        for rows in &groups {
            let v = match (a.op, src) {
                (AggOp::CountRows, _) => Value::Int(rows.len() as i64),
                (_, None) => Value::Null,
                (AggOp::CountDistinct, Some(col)) => {
                    let set: HashSet<HashKey> = rows.iter().map(|&r| HashKey(col.values[r].clone())).collect();
                    Value::Int(set.len() as i64)
                }
                (AggOp::Sum | AggOp::Average, Some(col)) => {
                    let nums: Vec<&Value> = rows.iter().map(|&r| &col.values[r]).filter(|v| !v.is_null()).collect();
                    if nums.iter().any(|v| v.is_error()) {
                        Value::error("La columna contiene errores")
                    } else if nums.is_empty() {
                        Value::Null
                    } else if a.op == AggOp::Sum && nums.iter().all(|v| matches!(v, Value::Int(_))) {
                        Value::Int(nums.iter().map(|v| if let Value::Int(i) = v { *i } else { 0 }).sum())
                    } else {
                        let fs: Vec<f64> = nums.iter().filter_map(|v| v.as_f64()).collect();
                        if fs.len() != nums.len() {
                            Value::error("La columna contiene valores no numéricos")
                        } else {
                            let s: f64 = fs.iter().sum();
                            Value::Float(if a.op == AggOp::Sum { s } else { s / fs.len() as f64 })
                        }
                    }
                }
                (AggOp::Min | AggOp::Max, Some(col)) => {
                    let it = rows.iter().map(|&r| &col.values[r]).filter(|v| !v.is_null());
                    let best = if a.op == AggOp::Min {
                        it.min_by(|x, y| x.compare(y))
                    } else {
                        it.max_by(|x, y| x.compare(y))
                    };
                    best.cloned().unwrap_or(Value::Null)
                }
            };
            values.push(v);
        }
        let dtype = match a.op {
            AggOp::CountRows | AggOp::CountDistinct => DataType::Integer,
            AggOp::Average => DataType::Decimal,
            AggOp::Sum => {
                if src.is_some_and(|c| c.dtype == DataType::Integer) {
                    DataType::Integer
                } else {
                    DataType::Decimal
                }
            }
            AggOp::Min | AggOp::Max => src.map(|c| c.dtype).unwrap_or(DataType::Any),
        };
        let name = unique_name(&a.name, |n| out.column_index(n).is_some());
        out.columns.push(Column::new(name, dtype, values));
    }
    Ok(out)
}

/// Builds the automatic steps Power Query adds after loading a source:
/// "Encabezados promovidos" + "Tipo cambiado".
pub fn initial_steps(source: &Table, promote_headers: bool) -> Vec<Step> {
    let mut steps = Vec::new();
    let promoted;
    let table = if promote_headers && source.row_count() > 0 {
        steps.push(Step::PromoteHeaders);
        promoted = Step::PromoteHeaders.apply(source).unwrap_or_else(|_| source.clone());
        &promoted
    } else {
        source
    };
    let types: Vec<(String, DataType)> = table
        .columns
        .iter()
        .map(|c| (c.name.clone(), infer_type(c.values.iter())))
        .collect();
    if !types.is_empty() {
        steps.push(Step::ChangeTypes(types));
    }
    steps
}

/// Heuristic used for Excel sheets: the first row looks like headers when it is
/// all text and the rest of the table has some non-text values.
pub fn looks_like_header_row(t: &Table) -> bool {
    if t.row_count() < 2 {
        return t.row_count() == 1;
    }
    let first_all_text = t
        .columns
        .iter()
        .all(|c| matches!(c.values[0], Value::Text(_) | Value::Null));
    if !first_all_text {
        return false;
    }
    let first_types: Vec<DataType> = t
        .columns
        .iter()
        .map(|c| infer_type(std::iter::once(&c.values[0])))
        .collect();
    let rest_types: Vec<DataType> = t
        .columns
        .iter()
        .map(|c| infer_type(c.values.iter().skip(1).take(200)))
        .collect();
    first_types.iter().zip(&rest_types).any(|(a, b)| a != b) || t.columns.iter().all(|c| !c.values[0].is_null())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinKind {
    LeftOuter,
    Inner,
}

impl JoinKind {
    pub fn label(self) -> &'static str {
        match self {
            JoinKind::LeftOuter => "Externa izquierda (todas las filas izq.)",
            JoinKind::Inner => "Interna (solo coincidencias)",
        }
    }
}

/// Combines (merges) two tables on matching key columns, like Power Query Merge Queries.
pub fn merge_tables(
    left: &Table,
    right: &Table,
    left_col: &str,
    right_col: &str,
    kind: JoinKind,
    new_name: &str,
) -> Result<Table, String> {
    let li = left.require_column(left_col)?;
    let ri = right.require_column(right_col)?;

    let mut right_index: HashMap<String, Vec<usize>> = HashMap::new();
    for r in 0..right.row_count() {
        let key = right.columns[ri].values[r].display();
        right_index.entry(key).or_default().push(r);
    }

    let mut out_cols: Vec<Column> = left
        .columns
        .iter()
        .map(|c| Column::new(c.name.clone(), c.dtype, Vec::new()))
        .collect();
    let right_col_indices: Vec<usize> = (0..right.column_count()).filter(|&i| i != ri).collect();
    for &ci in &right_col_indices {
        let cname = if out_cols.iter().any(|c| c.name == right.columns[ci].name) {
            format!("{}.{}", right.name, right.columns[ci].name)
        } else {
            right.columns[ci].name.clone()
        };
        out_cols.push(Column::new(cname, right.columns[ci].dtype, Vec::new()));
    }

    for lr in 0..left.row_count() {
        let key = left.columns[li].values[lr].display();
        if let Some(matches) = right_index.get(&key) {
            for &rr in matches {
                for (ci, col) in left.columns.iter().enumerate() {
                    out_cols[ci].values.push(col.values[lr].clone());
                }
                for (offset, &rci) in right_col_indices.iter().enumerate() {
                    out_cols[left.column_count() + offset]
                        .values
                        .push(right.columns[rci].values[rr].clone());
                }
            }
        } else if kind == JoinKind::LeftOuter {
            for (ci, col) in left.columns.iter().enumerate() {
                out_cols[ci].values.push(col.values[lr].clone());
            }
            for offset in 0..right_col_indices.len() {
                out_cols[left.column_count() + offset]
                    .values
                    .push(Value::Null);
            }
        }
    }

    Ok(Table::new(new_name, out_cols))
}

/// Appends (unions) two tables vertically by column name, like Power Query Append Queries.
pub fn append_tables(first: &Table, second: &Table, new_name: &str) -> Table {
    let mut col_names: Vec<String> = first.column_names();
    for c in &second.columns {
        if !col_names.contains(&c.name) {
            col_names.push(c.name.clone());
        }
    }
    let mut out_cols: Vec<Column> = col_names
        .iter()
        .map(|name| {
            let mut vals = Vec::with_capacity(first.row_count() + second.row_count());
            if let Some(ci) = first.column_index(name) {
                vals.extend(first.columns[ci].values.iter().cloned());
            } else {
                vals.extend(std::iter::repeat(Value::Null).take(first.row_count()));
            }
            if let Some(ci) = second.column_index(name) {
                vals.extend(second.columns[ci].values.iter().cloned());
            } else {
                vals.extend(std::iter::repeat(Value::Null).take(second.row_count()));
            }
            let dtype = super::value::native_type(vals.iter());
            Column::new(name.clone(), dtype, vals)
        })
        .collect();
    for col in &mut out_cols {
        if col.dtype == DataType::Any {
            col.dtype = DataType::Text;
        }
    }
    Table::new(new_name, out_cols)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Table {
        let rows = vec![
            vec![Value::text("Región"), Value::text("Producto"), Value::text("Ventas")],
            vec![Value::text("Norte"), Value::text("A"), Value::text("100")],
            vec![Value::text("Sur"), Value::text("B"), Value::text("250,5")],
            vec![Value::text("Norte"), Value::text("B"), Value::text("50")],
            vec![Value::text("Norte"), Value::text("A"), Value::text("100")],
        ];
        Table::from_rows("t", rows)
    }

    fn run(steps: &[Step]) -> Table {
        steps.iter().fold(sample(), |t, s| s.apply(&t).expect("step should apply"))
    }

    #[test]
    fn promote_and_detect_types() {
        let steps = initial_steps(&sample(), true);
        let t = run(&steps);
        assert_eq!(t.column_names(), vec!["Región", "Producto", "Ventas"]);
        assert_eq!(t.columns[2].dtype, DataType::Decimal);
        assert_eq!(t.columns[2].values[1], Value::Float(250.5));
    }

    #[test]
    fn filter_sort_and_dedupe() {
        let mut steps = initial_steps(&sample(), true);
        steps.push(Step::RemoveDuplicates(vec![]));
        steps.push(Step::FilterRows {
            column: "Ventas".into(),
            op: FilterOp::GreaterOrEqual,
            value: "60".into(),
        });
        steps.push(Step::Sort {
            column: "Ventas".into(),
            descending: true,
        });
        let t = run(&steps);
        assert_eq!(t.row_count(), 2);
        assert_eq!(t.columns[0].values[0], Value::text("Sur"));
    }

    #[test]
    fn group_by_region() {
        let mut steps = initial_steps(&sample(), true);
        steps.push(Step::GroupBy {
            keys: vec!["Región".into()],
            aggregations: vec![
                Aggregation {
                    name: "Total".into(),
                    op: AggOp::Sum,
                    column: "Ventas".into(),
                },
                Aggregation {
                    name: "Filas".into(),
                    op: AggOp::CountRows,
                    column: String::new(),
                },
            ],
        });
        let t = run(&steps);
        assert_eq!(t.row_count(), 2);
        assert_eq!(t.columns[1].values[0], Value::Float(250.0));
        assert_eq!(t.columns[2].values[0], Value::Int(3));
    }

    #[test]
    fn custom_column_and_split() {
        let mut steps = initial_steps(&sample(), true);
        steps.push(Step::AddCustomColumn {
            name: "Doble".into(),
            expression: "[Ventas] * 2".into(),
        });
        steps.push(Step::AddCustomColumn {
            name: "Clave".into(),
            expression: "[Región] & \"-\" & [Producto]".into(),
        });
        steps.push(Step::SplitColumn {
            column: "Clave".into(),
            delimiter: "-".into(),
        });
        let t = run(&steps);
        assert_eq!(t.columns[3].values[0], Value::Float(200.0));
        assert_eq!(t.column_names()[4..], ["Clave.1".to_string(), "Clave.2".to_string()]);
    }

    #[test]
    fn missing_column_is_an_error() {
        let step = Step::RemoveColumns(vec!["NoExiste".into()]);
        assert!(step.apply(&sample()).is_err());
    }

    #[test]
    fn merges_and_appends_tables() {
        let left = Table::new(
            "Ventas",
            vec![
                Column::new("Prod", DataType::Text, vec![Value::text("A"), Value::text("B")]),
                Column::new("Qty", DataType::Integer, vec![Value::Int(2), Value::Int(5)]),
            ],
        );
        let right = Table::new(
            "Productos",
            vec![
                Column::new("Prod", DataType::Text, vec![Value::text("A")]),
                Column::new("Cat", DataType::Text, vec![Value::text("Tech")]),
            ],
        );
        let merged = merge_tables(&left, &right, "Prod", "Prod", JoinKind::LeftOuter, "Merged").unwrap();
        assert_eq!(merged.row_count(), 2);
        assert_eq!(merged.columns[2].values[0], Value::text("Tech"));
        assert_eq!(merged.columns[2].values[1], Value::Null);

        let appended = append_tables(&left, &right, "Unida");
        assert_eq!(appended.row_count(), 3);
        assert_eq!(appended.column_names(), vec!["Prod", "Qty", "Cat"]);
    }
}
