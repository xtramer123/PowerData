//! Transformation steps (Power Query "Applied steps").

use super::expr;
use super::table::{unique_name, Column, Table};
use super::value::{infer_type, native_type, DataType, HashKey, Value};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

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
    Clean,
    Length,
}

impl TextOp {
    pub const ALL: [TextOp; 6] = [
        TextOp::Lower,
        TextOp::Upper,
        TextOp::Capitalize,
        TextOp::Trim,
        TextOp::Clean,
        TextOp::Length,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TextOp::Trim => "Recortar",
            TextOp::Upper => "MAYÚSCULAS",
            TextOp::Lower => "minúsculas",
            TextOp::Capitalize => "Poner En Mayúsculas Cada Palabra",
            TextOp::Clean => "Limpiar (caracteres de control)",
            TextOp::Length => "Longitud de texto",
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
    KeepBottomRows(usize),
    RemoveBottomRows(usize),
    ReverseRows,
    ReplaceValues { column: String, find: String, replace: String },
    TextTransform { column: String, op: TextOp },
    SplitColumn { column: String, delimiter: String },
    MergeColumns { columns: Vec<String>, separator: String, new_name: String },
    FillDown(String),
    FillUp(String),
    AddIndexColumn { name: String, start: i64 },
    AddCustomColumn { name: String, expression: String },
    ConditionalColumn {
        name: String,
        source_col: String,
        op: FilterOp,
        compare_value: String,
        then_value: String,
        else_value: String,
    },
    UnpivotColumns {
        columns: Vec<String>,
        attribute_name: String,
        value_name: String,
    },
    UnpivotOtherColumns {
        keep_columns: Vec<String>,
        attribute_name: String,
        value_name: String,
    },
    PivotColumn {
        names_column: String,
        values_column: String,
        agg: AggOp,
    },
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
            Step::KeepBottomRows(_) => "Últimas filas mantenidas".into(),
            Step::RemoveBottomRows(_) => "Últimas filas quitadas".into(),
            Step::ReverseRows => "Filas invertidas".into(),
            Step::ReplaceValues { .. } => "Valor reemplazado".into(),
            Step::TextTransform { op, .. } => match op {
                TextOp::Trim => "Texto recortado".into(),
                TextOp::Upper => "Texto en mayúsculas".into(),
                TextOp::Lower => "Texto en minúsculas".into(),
                TextOp::Capitalize => "Cada palabra en mayúscula".into(),
                TextOp::Clean => "Texto limpiado".into(),
                TextOp::Length => "Longitud calculada".into(),
            },
            Step::SplitColumn { .. } => "Dividir columna por delimitador".into(),
            Step::MergeColumns { .. } => "Columnas combinadas".into(),
            Step::FillDown(_) => "Rellenado hacia abajo".into(),
            Step::FillUp(_) => "Rellenado hacia arriba".into(),
            Step::AddIndexColumn { .. } => "Índice agregado".into(),
            Step::AddCustomColumn { name, .. } => format!("Personalizada agregada ({name})"),
            Step::ConditionalColumn { name, .. } => format!("Columna condicional ({name})"),
            Step::UnpivotColumns { .. } => "Columnas anuladas (Unpivot)".into(),
            Step::UnpivotOtherColumns { .. } => "Otras columnas anuladas (Unpivot)".into(),
            Step::PivotColumn { .. } => "Columna dinámica (Pivot)".into(),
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
            Step::KeepBottomRows(n) => format!("= Table.LastN({p}, {n})"),
            Step::RemoveBottomRows(n) => format!("= Table.RemoveLastN({p}, {n})"),
            Step::ReverseRows => format!("= Table.ReverseRows({p})"),
            Step::ReplaceValues { column, find, replace } => format!(
                "= Table.ReplaceValue({p}, \"{find}\", \"{replace}\", Replacer.ReplaceText, {{\"{column}\"}})"
            ),
            Step::TextTransform { column, op } => {
                let f = match op {
                    TextOp::Trim => "Text.Trim",
                    TextOp::Upper => "Text.Upper",
                    TextOp::Lower => "Text.Lower",
                    TextOp::Capitalize => "Text.Proper",
                    TextOp::Clean => "Text.Clean",
                    TextOp::Length => "Text.Length",
                };
                format!("= Table.TransformColumns({p}, {{{{\"{column}\", {f}}}}})")
            }
            Step::SplitColumn { column, delimiter } => format!(
                "= Table.SplitColumn({p}, \"{column}\", Splitter.SplitTextByDelimiter(\"{delimiter}\"))"
            ),
            Step::MergeColumns { columns, separator, new_name } => format!(
                "= Table.CombineColumns({p}, {{{}}}, Combiner.CombineTextByDelimiter(\"{separator}\"), \"{new_name}\")",
                quote_list(columns)
            ),
            Step::FillDown(c) => format!("= Table.FillDown({p}, {{\"{c}\"}})"),
            Step::FillUp(c) => format!("= Table.FillUp({p}, {{\"{c}\"}})"),
            Step::AddIndexColumn { name, start } => {
                format!("= Table.AddIndexColumn({p}, \"{name}\", {start}, 1, Int64.Type)")
            }
            Step::AddCustomColumn { name, expression } => {
                format!("= Table.AddColumn({p}, \"{name}\", each {expression})")
            }
            Step::ConditionalColumn { name, source_col, op, compare_value, then_value, else_value } => format!(
                "= Table.AddColumn({p}, \"{name}\", each if [{source_col}] {op:?} \"{compare_value}\" then \"{then_value}\" else \"{else_value}\")"
            ),
            Step::UnpivotColumns { columns, attribute_name, value_name } => format!(
                "= Table.Unpivot({p}, {{{}}}, \"{attribute_name}\", \"{value_name}\")",
                quote_list(columns)
            ),
            Step::UnpivotOtherColumns { keep_columns, attribute_name, value_name } => format!(
                "= Table.UnpivotOtherColumns({p}, {{{}}}, \"{attribute_name}\", \"{value_name}\")",
                quote_list(keep_columns)
            ),
            Step::PivotColumn { names_column, values_column, agg } => format!(
                "= Table.Pivot({p}, List.Distinct({p}[{names_column}]), \"{names_column}\", \"{values_column}\", {:?})",
                agg
            ),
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
            Step::KeepBottomRows(n) => {
                let start = t.row_count().saturating_sub(*n);
                let idx: Vec<usize> = (start..t.row_count()).collect();
                Ok(t.take_rows(&idx))
            }
            Step::RemoveBottomRows(n) => {
                let end = t.row_count().saturating_sub(*n);
                let idx: Vec<usize> = (0..end).collect();
                Ok(t.take_rows(&idx))
            }
            Step::ReverseRows => {
                let idx: Vec<usize> = (0..t.row_count()).rev().collect();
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
                if *op == TextOp::Length {
                    for v in out.columns[i].values.iter_mut() {
                        if !v.is_null() {
                            *v = Value::Int(v.as_text().chars().count() as i64);
                        }
                    }
                    out.columns[i].dtype = DataType::Integer;
                    return Ok(out);
                }
                for v in out.columns[i].values.iter_mut() {
                    if let Value::Text(s) = v {
                        let n = match op {
                            TextOp::Trim => s.trim().to_string(),
                            TextOp::Upper => s.to_uppercase(),
                            TextOp::Lower => s.to_lowercase(),
                            TextOp::Capitalize => capitalize_words(s),
                            TextOp::Clean => s.chars().filter(|c| !c.is_control()).collect(),
                            TextOp::Length => unreachable!(),
                        };
                        *v = Value::text(n);
                    }
                }
                Ok(out)
            }
            Step::SplitColumn { column, delimiter } => split_column(t, column, delimiter),
            Step::MergeColumns { columns, separator, new_name } => {
                if columns.is_empty() {
                    return Err("Selecciona al menos una columna para combinar.".into());
                }
                let indices: Vec<usize> = columns
                    .iter()
                    .map(|c| t.require_column(c))
                    .collect::<Result<_, _>>()?;
                let values: Vec<Value> = (0..t.row_count())
                    .map(|r| {
                        let joined = indices
                            .iter()
                            .map(|&ci| t.columns[ci].values[r].as_text())
                            .collect::<Vec<_>>()
                            .join(separator);
                        Value::text(joined)
                    })
                    .collect();
                let mut out_cols: Vec<Column> = t
                    .columns
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !indices.contains(i))
                    .map(|(_, c)| c.clone())
                    .collect();
                let final_name = unique_name(new_name, |n| out_cols.iter().any(|c| c.name == n));
                out_cols.push(Column::new(final_name, DataType::Text, values));
                Ok(Table::new(t.name.clone(), out_cols))
            }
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
            Step::FillUp(column) => {
                let i = t.require_column(column)?;
                let mut out = t.clone();
                let mut next = Value::Null;
                for v in out.columns[i].values.iter_mut().rev() {
                    if v.is_null() {
                        *v = next.clone();
                    } else {
                        next = v.clone();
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
            Step::ConditionalColumn { name, source_col, op, compare_value, then_value, else_value } => {
                let ci = t.require_column(source_col)?;
                let mask = filter_mask(&t.columns[ci], *op, compare_value)?;
                let values: Vec<Value> = mask
                    .into_iter()
                    .map(|m| Value::from_raw(if m { then_value } else { else_value }))
                    .collect();
                let dtype = infer_type(values.iter());
                let mut out = t.clone();
                out.columns.push(Column::new(t.unique_name(name), dtype, values));
                Ok(out)
            }
            Step::UnpivotColumns { columns, attribute_name, value_name } => {
                if columns.is_empty() {
                    return Err("Selecciona al menos una columna para anular dinamización.".into());
                }
                let unpivot_idx: Vec<usize> = columns
                    .iter()
                    .map(|c| t.require_column(c))
                    .collect::<Result<_, _>>()?;
                let keep_idx: Vec<usize> = (0..t.column_count())
                    .filter(|i| !unpivot_idx.contains(i))
                    .collect();
                Ok(unpivot_by_indices(t, &keep_idx, &unpivot_idx, attribute_name, value_name))
            }
            Step::UnpivotOtherColumns { keep_columns, attribute_name, value_name } => {
                let keep_idx: Vec<usize> = keep_columns
                    .iter()
                    .map(|c| t.require_column(c))
                    .collect::<Result<_, _>>()?;
                let unpivot_idx: Vec<usize> = (0..t.column_count())
                    .filter(|i| !keep_idx.contains(i))
                    .collect();
                if unpivot_idx.is_empty() {
                    return Err("No hay columnas restantes para anular dinamización.".into());
                }
                Ok(unpivot_by_indices(t, &keep_idx, &unpivot_idx, attribute_name, value_name))
            }
            Step::PivotColumn { names_column, values_column, agg } => {
                pivot_column(t, names_column, values_column, *agg)
            }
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

fn filter_mask(col: &Column, op: FilterOp, value: &str) -> Result<Vec<bool>, String> {
    let textual = matches!(col.dtype, DataType::Text | DataType::Any);
    let target = if textual {
        Value::text(value)
    } else {
        match Value::text(value).convert(col.dtype) {
            Value::Error(_)
                if op.needs_value()
                    && !matches!(
                        op,
                        FilterOp::Contains
                            | FilterOp::NotContains
                            | FilterOp::BeginsWith
                            | FilterOp::EndsWith
                    ) =>
            {
                return Err(format!(
                    "El valor \"{value}\" no es válido para una columna de tipo {}.",
                    col.dtype.label()
                ))
            }
            v => v,
        }
    };
    let needle = value.to_lowercase();
    Ok(col
        .values
        .iter()
        .map(|v| match op {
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
            FilterOp::Contains
            | FilterOp::NotContains
            | FilterOp::BeginsWith
            | FilterOp::EndsWith => {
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
            FilterOp::GreaterThan
            | FilterOp::GreaterOrEqual
            | FilterOp::LessThan
            | FilterOp::LessOrEqual => {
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
        })
        .collect())
}

fn filter_rows(t: &Table, column: &str, op: FilterOp, value: &str) -> Result<Table, String> {
    let col = &t.columns[t.require_column(column)?];
    let mask = filter_mask(col, op, value)?;
    let idx: Vec<usize> = mask
        .into_iter()
        .enumerate()
        .filter_map(|(r, keep)| keep.then_some(r))
        .collect();
    Ok(t.take_rows(&idx))
}

fn unpivot_by_indices(
    t: &Table,
    keep_idx: &[usize],
    unpivot_idx: &[usize],
    attribute_name: &str,
    value_name: &str,
) -> Table {
    let mut out_cols: Vec<Column> = keep_idx
        .iter()
        .map(|&ci| Column::new(t.columns[ci].name.clone(), t.columns[ci].dtype, Vec::new()))
        .collect();
    let attr_final = unique_name(attribute_name, |n| out_cols.iter().any(|c| c.name == n));
    out_cols.push(Column::new(attr_final, DataType::Text, Vec::new()));
    let val_final = unique_name(value_name, |n| out_cols.iter().any(|c| c.name == n));
    out_cols.push(Column::new(val_final, DataType::Any, Vec::new()));

    let attr_pos = keep_idx.len();
    let val_pos = attr_pos + 1;

    for r in 0..t.row_count() {
        for &ui in unpivot_idx {
            let v = &t.columns[ui].values[r];
            if v.is_null() {
                continue;
            }
            for (pos, &ki) in keep_idx.iter().enumerate() {
                out_cols[pos].values.push(t.columns[ki].values[r].clone());
            }
            out_cols[attr_pos].values.push(Value::text(&t.columns[ui].name));
            out_cols[val_pos].values.push(v.clone());
        }
    }
    out_cols[val_pos].dtype = infer_type(out_cols[val_pos].values.iter());
    Table::new(t.name.clone(), out_cols)
}

fn pivot_column(
    t: &Table,
    names_column: &str,
    values_column: &str,
    agg: AggOp,
) -> Result<Table, String> {
    let name_ci = t.require_column(names_column)?;
    let val_ci = t.require_column(values_column)?;
    let key_idx: Vec<usize> = (0..t.column_count())
        .filter(|&i| i != name_ci && i != val_ci)
        .collect();

    let mut pivot_names: Vec<String> = Vec::new();
    let mut groups: BTreeMap<Vec<String>, HashMap<String, Vec<&Value>>> = BTreeMap::new();
    let mut row_keys: BTreeMap<Vec<String>, Vec<Value>> = BTreeMap::new();

    for r in 0..t.row_count() {
        let rk_vals: Vec<Value> = key_idx.iter().map(|&ki| t.columns[ki].values[r].clone()).collect();
        let rk_str: Vec<String> = rk_vals.iter().map(Value::display).collect();
        let p_name = t.columns[name_ci].values[r].display();
        if !pivot_names.contains(&p_name) {
            pivot_names.push(p_name.clone());
        }
        row_keys.entry(rk_str.clone()).or_insert(rk_vals);
        groups
            .entry(rk_str)
            .or_default()
            .entry(p_name)
            .or_default()
            .push(&t.columns[val_ci].values[r]);
    }

    let mut out_cols: Vec<Column> = key_idx
        .iter()
        .map(|&ki| Column::new(t.columns[ki].name.clone(), t.columns[ki].dtype, Vec::new()))
        .collect();
    for pname in &pivot_names {
        let cname = unique_name(pname, |n| out_cols.iter().any(|c| c.name == n));
        out_cols.push(Column::new(cname, DataType::Any, Vec::new()));
    }

    for (rk_str, by_name) in &groups {
        let rk_vals = &row_keys[rk_str];
        for (pos, v) in rk_vals.iter().enumerate() {
            out_cols[pos].values.push(v.clone());
        }
        for (pi, pname) in pivot_names.iter().enumerate() {
            let cell = match by_name.get(pname) {
                None => Value::Null,
                Some(vals) => match agg {
                    AggOp::CountRows => Value::Int(vals.len() as i64),
                    AggOp::CountDistinct => {
                        let s: HashSet<HashKey> = vals
                            .iter()
                            .filter(|v| !v.is_null())
                            .map(|v| HashKey((*v).clone()))
                            .collect();
                        Value::Int(s.len() as i64)
                    }
                    AggOp::Sum | AggOp::Average => {
                        let nums: Vec<f64> = vals.iter().filter_map(|v| v.as_f64()).collect();
                        if nums.is_empty() {
                            Value::Null
                        } else {
                            let s: f64 = nums.iter().sum();
                            Value::Float(if agg == AggOp::Sum { s } else { s / nums.len() as f64 })
                        }
                    }
                    AggOp::Min => vals
                        .iter()
                        .filter(|v| !v.is_null())
                        .min_by(|a, b| a.compare(b))
                        .map(|v| (*v).clone())
                        .unwrap_or(Value::Null),
                    AggOp::Max => vals
                        .iter()
                        .filter(|v| !v.is_null())
                        .max_by(|a, b| a.compare(b))
                        .map(|v| (*v).clone())
                        .unwrap_or(Value::Null),
                },
            };
            out_cols[key_idx.len() + pi].values.push(cell);
        }
    }
    for col in out_cols.iter_mut().skip(key_idx.len()) {
        col.dtype = infer_type(col.values.iter());
    }
    Ok(Table::new(t.name.clone(), out_cols))
}

#[derive(Debug, Clone)]
pub struct ColumnProfile {
    pub total: usize,
    pub valid: usize,
    pub empty: usize,
    pub errors: usize,
    pub distinct: usize,
    pub unique: usize,
    pub min: Option<String>,
    pub max: Option<String>,
    pub mean: Option<f64>,
}

/// Computes Power Query-style column quality and distribution statistics.
pub fn profile_column(
    table: &Table,
    col_name: &str,
    max_rows: Option<usize>,
) -> Option<ColumnProfile> {
    let ci = table.column_index(col_name)?;
    let col = &table.columns[ci];
    let limit = max_rows.map_or(col.values.len(), |m| m.min(col.values.len()));
    let slice = &col.values[..limit];

    let mut valid = 0usize;
    let mut empty = 0usize;
    let mut errors = 0usize;
    let mut counts: HashMap<HashKey, usize> = HashMap::new();
    let mut min_v: Option<&Value> = None;
    let mut max_v: Option<&Value> = None;
    let mut num_sum = 0.0f64;
    let mut num_count = 0usize;

    for v in slice {
        if v.is_error() {
            errors += 1;
        } else if v.is_blank() {
            empty += 1;
        } else {
            valid += 1;
            *counts.entry(HashKey(v.clone())).or_insert(0) += 1;
            if min_v.is_none_or(|m| v.compare(m) == Ordering::Less) {
                min_v = Some(v);
            }
            if max_v.is_none_or(|m| v.compare(m) == Ordering::Greater) {
                max_v = Some(v);
            }
            if let Some(n) = v.as_f64() {
                num_sum += n;
                num_count += 1;
            }
        }
    }

    let distinct = counts.len();
    let unique = counts.values().filter(|&&c| c == 1).count();
    let mean = (num_count > 0 && col.dtype.is_numeric()).then_some(num_sum / num_count as f64);

    Some(ColumnProfile {
        total: slice.len(),
        valid,
        empty,
        errors,
        distinct,
        unique,
        min: min_v.map(Value::display),
        max: max_v.map(Value::display),
        mean,
    })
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

    #[test]
    fn extended_power_query_transforms_and_profiling() {
        let base = Table::new(
            "Datos",
            vec![
                Column::new("Cat", DataType::Text, vec![Value::text("A"), Value::text("B"), Value::text("C")]),
                Column::new("Ene", DataType::Integer, vec![Value::Int(10), Value::Int(20), Value::Int(30)]),
                Column::new("Feb", DataType::Integer, vec![Value::Int(15), Value::Int(25), Value::Int(35)]),
            ],
        );

        // Unpivot & UnpivotOtherColumns & Pivot
        let unp = Step::UnpivotColumns {
            columns: vec!["Ene".into(), "Feb".into()],
            attribute_name: "Mes".into(),
            value_name: "Monto".into(),
        }
        .apply(&base)
        .unwrap();
        assert_eq!(unp.row_count(), 6);
        assert_eq!(unp.column_names(), vec!["Cat", "Mes", "Monto"]);

        let unp_other = Step::UnpivotOtherColumns {
            keep_columns: vec!["Cat".into()],
            attribute_name: "Mes".into(),
            value_name: "Monto".into(),
        }
        .apply(&base)
        .unwrap();
        assert_eq!(unp_other.row_count(), 6);

        let piv = Step::PivotColumn {
            names_column: "Mes".into(),
            values_column: "Monto".into(),
            agg: AggOp::Sum,
        }
        .apply(&unp)
        .unwrap();
        assert_eq!(piv.row_count(), 3);
        assert_eq!(piv.column_names(), vec!["Cat", "Ene", "Feb"]);

        // FillUp, KeepBottomRows, RemoveBottomRows, ReverseRows
        let with_nulls = Table::new(
            "F",
            vec![Column::new("X", DataType::Text, vec![Value::Null, Value::text("ok\u{0007}"), Value::Null])],
        );
        let filled = Step::FillUp("X".into()).apply(&with_nulls).unwrap();
        assert_eq!(filled.columns[0].values[0], Value::text("ok\u{0007}"));
        let cleaned = Step::TextTransform { column: "X".into(), op: TextOp::Clean }.apply(&filled).unwrap();
        assert_eq!(cleaned.columns[0].values[0], Value::text("ok"));
        let lens = Step::TextTransform { column: "X".into(), op: TextOp::Length }.apply(&cleaned).unwrap();
        assert_eq!(lens.columns[0].values[0], Value::Int(2));

        assert_eq!(Step::KeepBottomRows(1).apply(&base).unwrap().row_count(), 1);
        assert_eq!(Step::RemoveBottomRows(1).apply(&base).unwrap().row_count(), 2);
        let rev = Step::ReverseRows.apply(&base).unwrap();
        assert_eq!(rev.columns[0].values[0], Value::text("C"));

        // MergeColumns & ConditionalColumn
        let merged = Step::MergeColumns {
            columns: vec!["Cat".into(), "Ene".into()],
            separator: "-".into(),
            new_name: "Key".into(),
        }
        .apply(&base)
        .unwrap();
        assert_eq!(merged.columns.last().unwrap().values[0], Value::text("A-10"));

        let cond = Step::ConditionalColumn {
            name: "Alta".into(),
            source_col: "Ene".into(),
            op: FilterOp::GreaterThan,
            compare_value: "15".into(),
            then_value: "Si".into(),
            else_value: "No".into(),
        }
        .apply(&base)
        .unwrap();
        assert_eq!(cond.columns.last().unwrap().values[0], Value::text("No"));
        assert_eq!(cond.columns.last().unwrap().values[2], Value::text("Si"));

        // Data profiling
        let prof = profile_column(&base, "Ene", None).unwrap();
        assert_eq!(prof.total, 3);
        assert_eq!(prof.valid, 3);
        assert_eq!(prof.empty, 0);
        assert_eq!(prof.distinct, 3);
        assert_eq!(prof.mean, Some(20.0));
    }
}
