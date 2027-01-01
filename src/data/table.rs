//! Columnar in-memory table and model relationships.

use super::value::{DataType, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relationship {
    pub from_table: String,
    pub from_col: String,
    pub to_table: String,
    pub to_col: String,
    pub cardinality: Cardinality,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cardinality {
    ManyToOne,
    OneToOne,
    OneToMany,
}

impl Cardinality {
    pub const ALL: [Cardinality; 3] = [
        Cardinality::ManyToOne,
        Cardinality::OneToOne,
        Cardinality::OneToMany,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Cardinality::ManyToOne => "Varios a uno (*:1)",
            Cardinality::OneToOne => "Uno a uno (1:1)",
            Cardinality::OneToMany => "Uno a varios (1:*)",
        }
    }

    pub fn badges(self) -> (&'static str, &'static str) {
        match self {
            Cardinality::ManyToOne => ("*", "1"),
            Cardinality::OneToOne => ("1", "1"),
            Cardinality::OneToMany => ("1", "*"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Column {
    pub name: String,
    pub dtype: DataType,
    pub values: Vec<Value>,
}

impl Column {
    pub fn new(name: impl Into<String>, dtype: DataType, values: Vec<Value>) -> Self {
        Self {
            name: name.into(),
            dtype,
            values,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Table {
    pub name: String,
    pub columns: Vec<Column>,
}

impl Table {
    pub fn new(name: impl Into<String>, columns: Vec<Column>) -> Self {
        Self {
            name: name.into(),
            columns,
        }
    }

    /// Builds a table from (possibly ragged) rows. Columns are named Column1..N.
    pub fn from_rows(name: impl Into<String>, rows: Vec<Vec<Value>>) -> Self {
        let width = rows.iter().map(|r| r.len()).max().unwrap_or(0);
        let mut columns: Vec<Column> = (0..width)
            .map(|i| Column::new(format!("Column{}", i + 1), DataType::Any, Vec::with_capacity(rows.len())))
            .collect();
        for row in rows {
            let len = row.len();
            for (i, v) in row.into_iter().enumerate() {
                columns[i].values.push(v);
            }
            for col in columns.iter_mut().skip(len) {
                col.values.push(Value::Null);
            }
        }
        Self::new(name, columns)
    }

    pub fn row_count(&self) -> usize {
        self.columns.first().map_or(0, |c| c.values.len())
    }

    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == name)
    }

    pub fn require_column(&self, name: &str) -> Result<usize, String> {
        self.column_index(name)
            .ok_or_else(|| format!("No se encontró la columna \"{name}\" de la tabla."))
    }

    pub fn column_names(&self) -> Vec<String> {
        self.columns.iter().map(|c| c.name.clone()).collect()
    }

    /// Returns a new table containing only the given rows (in the given order).
    pub fn take_rows(&self, indices: &[usize]) -> Table {
        let columns = self
            .columns
            .iter()
            .map(|c| Column {
                name: c.name.clone(),
                dtype: c.dtype,
                values: indices.iter().map(|&i| c.values[i].clone()).collect(),
            })
            .collect();
        Table::new(self.name.clone(), columns)
    }

    pub fn head(&self, n: usize) -> Table {
        let n = n.min(self.row_count());
        let idx: Vec<usize> = (0..n).collect();
        self.take_rows(&idx)
    }

    /// Generates a column name that doesn't clash with existing ones ("Name", "Name.1", ...).
    pub fn unique_name(&self, base: &str) -> String {
        unique_name(base, |n| self.column_index(n).is_some())
    }

    /// Serializes the table to a UTF-8 CSV string.
    pub fn to_csv(&self) -> Result<String, String> {
        let mut wtr = csv::Writer::from_writer(Vec::new());
        wtr.write_record(self.columns.iter().map(|c| c.name.as_str()))
            .map_err(|e| format!("Error al escribir cabecera CSV: {e}"))?;
        let rows = self.row_count();
        for r in 0..rows {
            let record: Vec<String> = self
                .columns
                .iter()
                .map(|c| {
                    let v = &c.values[r];
                    if v.is_null() {
                        String::new()
                    } else {
                        v.display()
                    }
                })
                .collect();
            wtr.write_record(&record)
                .map_err(|e| format!("Error al escribir fila CSV: {e}"))?;
        }
        let bytes = wtr
            .into_inner()
            .map_err(|e| format!("Error al finalizar CSV: {e}"))?;
        String::from_utf8(bytes).map_err(|e| format!("Error de codificación UTF-8: {e}"))
    }
}

pub fn unique_name(base: &str, exists: impl Fn(&str) -> bool) -> String {
    if !exists(base) {
        return base.to_string();
    }
    let mut i = 1;
    loop {
        let candidate = format!("{base}.{i}");
        if !exists(&candidate) {
            return candidate;
        }
        i += 1;
    }
}

fn normalize_ident(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars().flat_map(char::to_lowercase) {
        match ch {
            ' ' | '_' | '-' => continue,
            'á' | 'à' | 'ä' | 'â' => out.push('a'),
            'é' | 'è' | 'ë' | 'ê' => out.push('e'),
            'í' | 'ì' | 'ï' | 'î' => out.push('i'),
            'ó' | 'ò' | 'ö' | 'ô' => out.push('o'),
            'ú' | 'ù' | 'ü' | 'û' => out.push('u'),
            'ñ' => out.push('n'),
            other => out.push(other),
        }
    }
    out
}

fn is_id_like(norm: &str) -> bool {
    norm.starts_with("id")
        || norm.ends_with("id")
        || norm.starts_with("cod")
        || norm.contains("key")
        || norm.contains("clave")
}

fn compatible_key_types(a: DataType, b: DataType) -> bool {
    matches!(
        (a, b),
        (DataType::Integer, DataType::Integer)
            | (DataType::Text, DataType::Text)
            | (DataType::Any, _)
            | (_, DataType::Any)
    )
}

/// Automatically detects candidate relationships between loaded tables based on
/// accent/case-insensitive column names, uniqueness on at least one side, and >=50% value overlap.
pub fn auto_detect_relationships(tables: &[Table], existing: &[Relationship]) -> Vec<Relationship> {
    use std::collections::HashSet;

    let mut detected: Vec<Relationship> = Vec::new();
    let already_linked = |a: &str, b: &str, det: &[Relationship]| -> bool {
        existing.iter().chain(det.iter()).any(|r| {
            (r.from_table == a && r.to_table == b) || (r.from_table == b && r.to_table == a)
        })
    };

    for i in 0..tables.len() {
        let t_a = &tables[i];
        if t_a.row_count() == 0 {
            continue;
        }
        for t_b in &tables[(i + 1)..] {
            if t_b.row_count() == 0 || already_linked(&t_a.name, &t_b.name, &detected) {
                continue;
            }

            let mut best: Option<((bool, bool, usize), Relationship)> = None;

            for col_a in &t_a.columns {
                let norm_a = normalize_ident(&col_a.name);
                if norm_a.len() < 2 {
                    continue;
                }
                let mut non_null_a = 0usize;
                let mut unique_a: HashSet<String> = HashSet::new();
                for v in &col_a.values {
                    if !v.is_null() {
                        non_null_a += 1;
                        unique_a.insert(v.display());
                    }
                }
                if non_null_a == 0 {
                    continue;
                }
                let a_is_key = non_null_a == t_a.row_count() && unique_a.len() == non_null_a;

                for col_b in &t_b.columns {
                    if !compatible_key_types(col_a.dtype, col_b.dtype) {
                        continue;
                    }
                    let norm_b = normalize_ident(&col_b.name);
                    if norm_a != norm_b {
                        continue;
                    }
                    let mut non_null_b = 0usize;
                    let mut unique_b: HashSet<String> = HashSet::new();
                    for v in &col_b.values {
                        if !v.is_null() {
                            non_null_b += 1;
                            unique_b.insert(v.display());
                        }
                    }
                    if non_null_b == 0 {
                        continue;
                    }
                    let b_is_key = non_null_b == t_b.row_count() && unique_b.len() == non_null_b;
                    if !a_is_key && !b_is_key {
                        continue;
                    }

                    let (from_t, from_c, from_u, to_t, to_c, to_u, card) =
                        if b_is_key && !a_is_key {
                            (t_a, col_a, &unique_a, t_b, col_b, &unique_b, Cardinality::ManyToOne)
                        } else if a_is_key && !b_is_key {
                            (t_b, col_b, &unique_b, t_a, col_a, &unique_a, Cardinality::ManyToOne)
                        } else if t_a.row_count() <= t_b.row_count() {
                            (t_a, col_a, &unique_a, t_b, col_b, &unique_b, Cardinality::OneToOne)
                        } else {
                            (t_b, col_b, &unique_b, t_a, col_a, &unique_a, Cardinality::OneToOne)
                        };

                    let matched = from_u.iter().filter(|v| to_u.contains(*v)).count();
                    if matched == 0 || (matched as f64 / from_u.len() as f64) < 0.5 {
                        continue;
                    }

                    let score = (
                        is_id_like(&norm_a),
                        card == Cardinality::ManyToOne,
                        matched,
                    );
                    if best.as_ref().is_none_or(|(s, _)| score > *s) {
                        best = Some((
                            score,
                            Relationship {
                                from_table: from_t.name.clone(),
                                from_col: from_c.name.clone(),
                                to_table: to_t.name.clone(),
                                to_col: to_c.name.clone(),
                                cardinality: card,
                            },
                        ));
                    }
                }
            }

            if let Some((_, rel)) = best {
                detected.push(rel);
            }
        }
    }

    detected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_table_to_csv_with_escaping() {
        let t = Table::new(
            "Ventas",
            vec![
                Column::new(
                    "Producto",
                    DataType::Text,
                    vec![Value::text("Café, Especial"), Value::Null],
                ),
                Column::new(
                    "Total",
                    DataType::Integer,
                    vec![Value::Int(42), Value::Int(10)],
                ),
            ],
        );
        let csv_out = t.to_csv().expect("should export CSV");
        assert_eq!(csv_out, "Producto,Total\n\"Café, Especial\",42\n,10\n");
    }

    #[test]
    fn auto_detects_accent_insensitive_keys_and_rejects_non_overlapping_cols() {
        let categorias = Table::new(
            "Categorías",
            vec![
                Column::new(
                    "idcategoria",
                    DataType::Integer,
                    vec![Value::Int(1), Value::Int(2)],
                ),
                Column::new(
                    "NombreCompañía",
                    DataType::Text,
                    vec![Value::text("CatA"), Value::text("CatB")],
                ),
            ],
        );
        let productos = Table::new(
            "Productos",
            vec![
                Column::new(
                    "IdCategoría",
                    DataType::Integer,
                    vec![Value::Int(1), Value::Int(1), Value::Int(2), Value::Int(99)],
                ),
                Column::new(
                    "NombreCompañía",
                    DataType::Text,
                    vec![
                        Value::text("Otro1"),
                        Value::text("Otro2"),
                        Value::text("Otro3"),
                        Value::text("Otro4"),
                    ],
                ),
            ],
        );
        let proveedores = Table::new(
            "Proveedores",
            vec![Column::new(
                "NombreCompañía",
                DataType::Text,
                vec![Value::text("ProvX"), Value::text("ProvY")],
            )],
        );
        let tables = [categorias, productos, proveedores];
        let detected = auto_detect_relationships(&tables, &[]);
        assert_eq!(
            detected,
            vec![Relationship {
                from_table: "Productos".into(),
                from_col: "IdCategoría".into(),
                to_table: "Categorías".into(),
                to_col: "idcategoria".into(),
                cardinality: Cardinality::ManyToOne,
            }]
        );
        assert!(auto_detect_relationships(&tables, &detected).is_empty());
    }
}
