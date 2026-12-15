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
}
