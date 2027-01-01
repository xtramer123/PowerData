//! Data sources: delimited text (CSV/TSV), Excel workbooks and pasted data.

use super::table::{Column, Table};
use super::value::{is_midnight, parse_datetime, DataType, Value};
use calamine::{open_workbook_auto, Data, Reader};
use encoding_rs::{UTF_16LE, UTF_8, WINDOWS_1252};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEncoding {
    Auto,
    Utf8,
    Windows1252,
    Utf16Le,
}

impl TextEncoding {
    pub const ALL: [TextEncoding; 4] = [
        TextEncoding::Auto,
        TextEncoding::Utf8,
        TextEncoding::Windows1252,
        TextEncoding::Utf16Le,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TextEncoding::Auto => "Detectar automáticamente",
            TextEncoding::Utf8 => "65001: Unicode (UTF-8)",
            TextEncoding::Windows1252 => "1252: Europeo occidental (Windows)",
            TextEncoding::Utf16Le => "1200: Unicode (UTF-16 LE)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delimiter {
    Auto,
    Comma,
    Semicolon,
    Tab,
    Pipe,
    Space,
}

impl Delimiter {
    pub const ALL: [Delimiter; 6] = [
        Delimiter::Auto,
        Delimiter::Comma,
        Delimiter::Semicolon,
        Delimiter::Tab,
        Delimiter::Pipe,
        Delimiter::Space,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Delimiter::Auto => "Detectar automáticamente",
            Delimiter::Comma => "Coma ( , )",
            Delimiter::Semicolon => "Punto y coma ( ; )",
            Delimiter::Tab => "Tabulación",
            Delimiter::Pipe => "Barra vertical ( | )",
            Delimiter::Space => "Espacio",
        }
    }

    fn byte(self) -> Option<u8> {
        match self {
            Delimiter::Auto => None,
            Delimiter::Comma => Some(b','),
            Delimiter::Semicolon => Some(b';'),
            Delimiter::Tab => Some(b'\t'),
            Delimiter::Pipe => Some(b'|'),
            Delimiter::Space => Some(b' '),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvOptions {
    pub delimiter: Delimiter,
    pub encoding: TextEncoding,
}

impl Default for CsvOptions {
    fn default() -> Self {
        Self {
            delimiter: Delimiter::Auto,
            encoding: TextEncoding::Auto,
        }
    }
}

/// Where a query's data comes from. Kept so the query can be refreshed.
#[derive(Debug, Clone)]
pub enum SourceSpec {
    Csv { path: PathBuf, options: CsvOptions },
    Excel { path: PathBuf, sheet: String },
    Json { path: PathBuf },
    Manual { text: String },
    Database {
        credentials: crate::data::db::DbCredentials,
        query: crate::data::db::DbQueryMode,
    },
}

impl SourceSpec {
    pub fn load(&self) -> Result<Table, String> {
        match self {
            SourceSpec::Csv { path, options } => load_csv(path, options),
            SourceSpec::Excel { path, sheet } => load_excel_sheet(path, sheet),
            SourceSpec::Json { path } => load_json(path),
            SourceSpec::Manual { text } => Ok(parse_pasted_text(text, "Tabla")),
            SourceSpec::Database { credentials, query } => {
                crate::data::db::load_source(credentials, query)
            }
        }
    }

    pub fn m_code(&self) -> String {
        match self {
            SourceSpec::Csv { path, options } => {
                let delim = match options.delimiter.byte() {
                    Some(b'\t') => "#(tab)".to_string(),
                    Some(b) => (b as char).to_string(),
                    None => "auto".to_string(),
                };
                format!(
                    "= Csv.Document(File.Contents(\"{}\"), [Delimiter=\"{}\"])",
                    path.display(),
                    delim
                )
            }
            SourceSpec::Excel { path, sheet } => format!(
                "= Excel.Workbook(File.Contents(\"{}\"), null, true){{[Item=\"{}\",Kind=\"Sheet\"]}}[Data]",
                path.display(),
                sheet
            ),
            SourceSpec::Json { path } => format!(
                "= Json.Document(File.Contents(\"{}\"))",
                path.display()
            ),
            SourceSpec::Manual { .. } => "= Table.FromRows(Json.Document(...))".to_string(),
            SourceSpec::Database { credentials, query } => {
                crate::data::db::m_code_for_db(&credentials.profile, query)
            }
        }
    }
}

pub fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Tabla".to_string())
}

pub fn decode_text(bytes: &[u8], encoding: TextEncoding) -> String {
    let text = match encoding {
        TextEncoding::Utf8 => UTF_8.decode(bytes).0.into_owned(),
        TextEncoding::Windows1252 => WINDOWS_1252.decode(bytes).0.into_owned(),
        TextEncoding::Utf16Le => UTF_16LE.decode(bytes).0.into_owned(),
        TextEncoding::Auto => {
            if bytes.starts_with(&[0xFF, 0xFE]) {
                UTF_16LE.decode(bytes).0.into_owned()
            } else if let Ok(s) = std::str::from_utf8(bytes) {
                s.to_string()
            } else {
                // Typical for CSVs exported by Excel on Spanish Windows.
                WINDOWS_1252.decode(bytes).0.into_owned()
            }
        }
    };
    text.trim_start_matches('\u{feff}').to_string()
}

/// Picks the delimiter whose count is most consistent across the first lines.
pub fn detect_delimiter(text: &str) -> u8 {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).take(20).collect();
    if lines.is_empty() {
        return b',';
    }
    let mut best = (b',', 0usize, 0usize);
    for cand in [b',', b';', b'\t', b'|'] {
        let counts: Vec<usize> = lines.iter().map(|l| count_outside_quotes(l, cand)).collect();
        let min = *counts.iter().min().unwrap_or(&0);
        let total: usize = counts.iter().sum();
        if (min, total) > (best.1, best.2) {
            best = (cand, min, total);
        }
    }
    if best.2 == 0 {
        b','
    } else {
        best.0
    }
}

fn count_outside_quotes(line: &str, delim: u8) -> usize {
    let mut in_quotes = false;
    let mut n = 0;
    for b in line.bytes() {
        if b == b'"' {
            in_quotes = !in_quotes;
        } else if b == delim && !in_quotes {
            n += 1;
        }
    }
    n
}

pub fn parse_delimited(text: &str, delimiter: u8, max_rows: Option<usize>) -> Result<Vec<Vec<Value>>, String> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    for (i, record) in reader.records().enumerate() {
        if max_rows.is_some_and(|m| i >= m) {
            break;
        }
        let record = record.map_err(|e| format!("Error en la fila {}: {e}", i + 1))?;
        rows.push(record.iter().map(Value::from_raw).collect());
    }
    Ok(rows)
}

pub fn csv_from_bytes(bytes: &[u8], name: &str, options: &CsvOptions, max_rows: Option<usize>) -> Result<Table, String> {
    let text = decode_text(bytes, options.encoding);
    let delim = options.delimiter.byte().unwrap_or_else(|| detect_delimiter(&text));
    let rows = parse_delimited(&text, delim, max_rows)?;
    Ok(Table::from_rows(name, rows))
}

pub fn load_csv(path: &Path, options: &CsvOptions) -> Result<Table, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("No se pudo leer {}: {e}", path.display()))?;
    csv_from_bytes(&bytes, &file_stem(path), options, None)
}

pub fn excel_sheet_names(path: &Path) -> Result<Vec<String>, String> {
    let wb = open_workbook_auto(path).map_err(|e| format!("No se pudo abrir el libro: {e}"))?;
    Ok(wb.sheet_names())
}

pub fn load_excel_sheet(path: &Path, sheet: &str) -> Result<Table, String> {
    let mut wb = open_workbook_auto(path).map_err(|e| format!("No se pudo abrir el libro: {e}"))?;
    let range = wb
        .worksheet_range(sheet)
        .map_err(|e| format!("No se pudo leer la hoja \"{sheet}\": {e}"))?;
    let rows: Vec<Vec<Value>> = range
        .rows()
        .map(|r| r.iter().map(excel_cell_to_value).collect())
        .collect();
    Ok(Table::from_rows(sheet, rows))
}

fn excel_cell_to_value(cell: &Data) -> Value {
    match cell {
        Data::Empty => Value::Null,
        Data::String(s) => Value::from_raw(s),
        Data::Float(f) => Value::Float(*f),
        Data::Int(i) => Value::Int(*i),
        Data::Bool(b) => Value::Bool(*b),
        Data::DateTime(dt) => {
            if dt.is_duration() {
                Value::Float(dt.as_f64())
            } else {
                match dt.as_datetime() {
                    Some(ndt) if is_midnight(&ndt) => Value::Date(ndt.date()),
                    Some(ndt) => Value::DateTime(ndt),
                    None => Value::Float(dt.as_f64()),
                }
            }
        }
        Data::DateTimeIso(s) => parse_datetime(s)
            .map(Value::DateTime)
            .unwrap_or_else(|| Value::text(s)),
        Data::DurationIso(s) => Value::text(s),
        Data::Error(e) => Value::error(format!("Error de Excel: {e:?}")),
    }
}

/// Parses data typed or pasted by the user (tab separated when copied from Excel).
pub fn parse_pasted_text(text: &str, name: &str) -> Table {
    let delim = detect_delimiter(text);
    let rows = parse_delimited(text, delim, None).unwrap_or_default();
    Table::from_rows(name, rows)
}

pub fn load_json(path: &Path) -> Result<Table, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("No se pudo leer el JSON: {e}"))?;
    json_from_bytes(&bytes, &file_stem(path))
}

pub fn json_from_bytes(bytes: &[u8], name: &str) -> Result<Table, String> {
    let root: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("JSON inválido: {e}"))?;
    let items: &[serde_json::Value] = match &root {
        serde_json::Value::Array(arr) => arr.as_slice(),
        serde_json::Value::Object(map) => map
            .values()
            .find_map(|v| v.as_array().map(|a| a.as_slice()))
            .ok_or("El JSON debe ser un arreglo de objetos o contener un arreglo")?,
        _ => return Err("El JSON debe ser un arreglo de objetos".into()),
    };

    let mut col_names: Vec<String> = Vec::new();
    for item in items {
        if let Some(obj) = item.as_object() {
            for k in obj.keys() {
                if !col_names.contains(k) {
                    col_names.push(k.clone());
                }
            }
        }
    }
    if col_names.is_empty() {
        return Err("No se encontraron objetos con propiedades en el JSON".into());
    }

    let mut cols: Vec<Column> = col_names
        .iter()
        .map(|k| Column::new(k.clone(), DataType::Any, Vec::with_capacity(items.len())))
        .collect();

    for item in items {
        let obj = item.as_object();
        for (ci, key) in col_names.iter().enumerate() {
            let val = match obj.and_then(|o| o.get(key)) {
                None | Some(serde_json::Value::Null) => Value::Null,
                Some(serde_json::Value::Bool(b)) => Value::Bool(*b),
                Some(serde_json::Value::Number(n)) => {
                    if let Some(i) = n.as_i64() {
                        Value::Int(i)
                    } else if let Some(f) = n.as_f64() {
                        Value::Float(f)
                    } else {
                        Value::text(n.to_string())
                    }
                }
                Some(serde_json::Value::String(s)) => Value::from_raw(s),
                Some(other) => Value::text(other.to_string()),
            };
            cols[ci].values.push(val);
        }
    }
    for col in &mut cols {
        col.dtype = super::value::native_type(col.values.iter());
    }
    Ok(Table::new(name, cols))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_delimiters() {
        assert_eq!(detect_delimiter("a;b;c\n1;2;3\n"), b';');
        assert_eq!(detect_delimiter("a,b\n\"1,5\",2\n"), b',');
        assert_eq!(detect_delimiter("a\tb\n1\t2\n"), b'\t');
    }

    #[test]
    fn decodes_windows_1252() {
        let bytes = b"Regi\xf3n;A\xf1o\n";
        assert_eq!(decode_text(bytes, TextEncoding::Auto), "Región;Año\n");
    }

    #[test]
    fn parses_ragged_csv() {
        let t = csv_from_bytes(b"a,b,c\n1,2\n", "t", &CsvOptions::default(), None).unwrap();
        assert_eq!(t.column_count(), 3);
        assert_eq!(t.row_count(), 2);
        assert!(t.columns[2].values[1].is_null());
    }

    #[test]
    fn reads_real_xlsx_workbook_and_transforms() {
        use crate::data::query::Query;
        use crate::data::transform::{initial_steps, looks_like_header_row, Step};
        use crate::data::value::DataType;

        let mut path = std::env::temp_dir();
        path.push("powerdata_test_workbook.xlsx");

        let mut wb = rust_xlsxwriter::Workbook::new();
        let sheet = wb.add_worksheet().set_name("Ventas").unwrap();
        sheet.write_string(0, 0, "Producto").unwrap();
        sheet.write_string(0, 1, "Unidades").unwrap();
        sheet.write_string(1, 0, "Laptop").unwrap();
        sheet.write_number(1, 1, 5).unwrap();
        sheet.write_string(2, 0, "Mouse").unwrap();
        sheet.write_number(2, 1, 12).unwrap();
        wb.save(&path).unwrap();

        let names = excel_sheet_names(&path).unwrap();
        assert_eq!(names, vec!["Ventas"]);

        let base = load_excel_sheet(&path, "Ventas").unwrap();
        assert!(looks_like_header_row(&base));
        let mut steps = initial_steps(&base, true);
        steps.push(Step::AddCustomColumn {
            name: "Doble".into(),
            expression: "[Unidades] * 2".into(),
        });
        let q = Query::new(
            "Ventas",
            SourceSpec::Excel {
                path: path.clone(),
                sheet: "Ventas".into(),
            },
            base,
            steps,
        );
        let result = q.evaluate_all().unwrap();
        assert_eq!(result.column_names(), vec!["Producto", "Unidades", "Doble"]);
        assert_eq!(result.columns[1].dtype, DataType::Integer);
        assert_eq!(result.columns[2].values[1], Value::Int(24));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn parses_json_array_of_objects() {
        let json = br#"[{"id": 1, "nombre": "Ana", "activo": true}, {"id": 2, "nombre": "Luis"}]"#;
        let t = json_from_bytes(json, "Usuarios").unwrap();
        assert_eq!(t.row_count(), 2);
        assert_eq!(t.column_names(), vec!["activo", "id", "nombre"]);
        assert_eq!(t.columns[1].values[0], Value::Int(1));
        assert_eq!(t.columns[0].values[1], Value::Null);
    }
}
