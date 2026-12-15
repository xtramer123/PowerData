use encoding_rs::{UTF_16LE, UTF_8};
use serde_json::{json, Value};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

#[derive(Debug, Clone)]
pub struct PbixDocument {
    pub file_name: String,
    pub entries: Vec<String>,
    pub pages: Vec<ReportPage>,
    pub tables: Vec<DataTable>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ReportPage {
    #[allow(dead_code)]
    pub name: String,
    pub display_name: String,
    pub width: f32,
    pub height: f32,
    pub visuals: Vec<VisualContainer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggFunc {
    Sum,
    Average,
    Count,
    Min,
    Max,
}

impl AggFunc {
    pub const ALL: [AggFunc; 5] = [
        AggFunc::Sum,
        AggFunc::Average,
        AggFunc::Count,
        AggFunc::Min,
        AggFunc::Max,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AggFunc::Sum => "Suma",
            AggFunc::Average => "Promedio",
            AggFunc::Count => "Recuento",
            AggFunc::Min => "Mínimo",
            AggFunc::Max => "Máximo",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct VisualBindings {
    /// Eje X / Categoría
    pub x_axis: Option<String>,
    /// Eje Y / Valores (con función de agregación)
    pub y_axis: Vec<(String, AggFunc)>,
    /// Leyenda / Serie
    pub legend: Option<String>,
    /// Filas (para Tabla / Matriz)
    pub rows: Vec<String>,
    /// Columnas (para Matriz)
    pub columns: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct VisualFormat {
    pub show_title: bool,
    pub show_labels: bool,
    pub accent_color: [u8; 3],
}

impl Default for VisualFormat {
    fn default() -> Self {
        Self {
            show_title: true,
            show_labels: true,
            accent_color: [17, 141, 255],
        }
    }
}

#[derive(Debug, Clone)]
pub struct VisualContainer {
    pub id: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub visual_type: String,
    pub title: Option<String>,
    pub fields: Vec<String>,
    pub bindings: VisualBindings,
    pub format: VisualFormat,
}

#[derive(Debug, Clone)]
pub struct DataTable {
    pub name: String,
    pub columns: Vec<String>,
}

pub fn encode_utf16le_bom(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + text.len() * 2);
    out.push(0xFF);
    out.push(0xFE);
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// Checks if a `.pbix` archive contains an embedded full PowerData project JSON.
pub fn read_embedded_project(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let bytes = read_zip_entry(&mut archive, "PowerData/project.json").ok()?;
    String::from_utf8(bytes).ok()
}

/// Saves a complete `.pbix` ZIP archive with Power BI `Report/Layout`, `DataModelSchema`,
/// and the full embedded `PowerData/project.json` (all tables, rows, measures & relationships).
pub fn save_pbix_archive(
    path: &Path,
    pages: &[ReportPage],
    tables: &[DataTable],
    project_json: &str,
) -> Result<(), String> {
    let file = File::create(path).map_err(|e| format!("No se pudo crear el .pbix: {e}"))?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    // 1. [Content_Types].xml
    let content_types = r#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/contenttypes">
  <Default Extension="json" ContentType="application/json" />
  <Override PartName="/Report/Layout" ContentType="application/json" />
  <Override PartName="/DataModelSchema" ContentType="application/json" />
</Types>"#;
    zip.start_file("[Content_Types].xml", opts)
        .map_err(|e| format!("Error ZIP: {e}"))?;
    zip.write_all(content_types.as_bytes())
        .map_err(|e| format!("Error escribiendo [Content_Types].xml: {e}"))?;

    // 2. Report/Layout (UTF-16LE BOM JSON)
    let sections: Vec<Value> = pages
        .iter()
        .map(|p| {
            let vcs: Vec<Value> = p
                .visuals
                .iter()
                .map(|v| {
                    let mut projections = serde_json::Map::new();
                    if let Some(x) = &v.bindings.x_axis {
                        projections.insert("Category".into(), json!([{ "queryRef": x }]));
                    }
                    if !v.bindings.y_axis.is_empty() {
                        let ys: Vec<Value> = v
                            .bindings
                            .y_axis
                            .iter()
                            .map(|(q, _)| json!({ "queryRef": q }))
                            .collect();
                        projections.insert("Values".into(), Value::Array(ys));
                    }
                    if let Some(l) = &v.bindings.legend {
                        projections.insert("Series".into(), json!([{ "queryRef": l }]));
                    }
                    if !v.bindings.rows.is_empty() {
                        let rs: Vec<Value> = v
                            .bindings
                            .rows
                            .iter()
                            .map(|q| json!({ "queryRef": q }))
                            .collect();
                        projections.insert("Rows".into(), Value::Array(rs));
                    }
                    if !v.bindings.columns.is_empty() {
                        let cs: Vec<Value> = v
                            .bindings
                            .columns
                            .iter()
                            .map(|q| json!({ "queryRef": q }))
                            .collect();
                        projections.insert("Columns".into(), Value::Array(cs));
                    }
                    let mut sv = json!({
                        "visualType": v.visual_type,
                        "projections": projections,
                    });
                    if let Some(title) = &v.title {
                        sv.as_object_mut().unwrap().insert(
                            "vcObjects".into(),
                            json!({
                                "title": [{
                                    "properties": {
                                        "text": {
                                            "expr": { "Literal": { "Value": format!("'{title}'") } }
                                        }
                                    }
                                }]
                            }),
                        );
                    }
                    let cfg = json!({
                        "name": v.id,
                        "singleVisual": sv,
                    });
                    json!({
                        "x": v.x,
                        "y": v.y,
                        "width": v.width,
                        "height": v.height,
                        "config": cfg.to_string(),
                    })
                })
                .collect();
            json!({
                "name": p.name,
                "displayName": p.display_name,
                "width": p.width,
                "height": p.height,
                "visualContainers": vcs,
            })
        })
        .collect();
    let layout_json = json!({ "sections": sections }).to_string();
    zip.start_file("Report/Layout", opts)
        .map_err(|e| format!("Error ZIP: {e}"))?;
    zip.write_all(&encode_utf16le_bom(&layout_json))
        .map_err(|e| format!("Error escribiendo Report/Layout: {e}"))?;

    // 3. DataModelSchema (UTF-16LE BOM JSON)
    let schema_tables: Vec<Value> = tables
        .iter()
        .map(|t| {
            let cols: Vec<Value> = t.columns.iter().map(|c| json!({ "name": c })).collect();
            json!({ "name": t.name, "columns": cols })
        })
        .collect();
    let schema_json = json!({ "model": { "tables": schema_tables } }).to_string();
    zip.start_file("DataModelSchema", opts)
        .map_err(|e| format!("Error ZIP: {e}"))?;
    zip.write_all(&encode_utf16le_bom(&schema_json))
        .map_err(|e| format!("Error escribiendo DataModelSchema: {e}"))?;

    // 4. PowerData/project.json (lossless multi-table project data)
    zip.start_file("PowerData/project.json", opts)
        .map_err(|e| format!("Error ZIP: {e}"))?;
    zip.write_all(project_json.as_bytes())
        .map_err(|e| format!("Error escribiendo PowerData/project.json: {e}"))?;

    zip.finish().map_err(|e| format!("Error finalizando .pbix: {e}"))?;
    Ok(())
}

/// Decodes Power BI internal JSON files, which are commonly UTF-16LE (with or without BOM)
/// or UTF-8.
pub fn decode_pbix_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = UTF_16LE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let (cow, _, _) = UTF_8.decode(&bytes[3..]);
        return cow.into_owned();
    }
    // Heuristic: Power BI Report/Layout is often UTF-16LE without BOM (every second byte is 0x00 for ASCII)
    if bytes.len() >= 4 && bytes[1] == 0x00 && bytes[3] == 0x00 {
        let (cow, _, _) = UTF_16LE.decode(bytes);
        return cow.into_owned();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

impl PbixDocument {
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("No se pudo abrir el archivo: {e}"))?;
        let mut archive =
            ZipArchive::new(file).map_err(|e| format!("El archivo no es un PBIX/ZIP válido: {e}"))?;

        let mut entries = Vec::with_capacity(archive.len());
        for i in 0..archive.len() {
            if let Ok(entry) = archive.by_index(i) {
                entries.push(entry.name().to_string());
            }
        }
        entries.sort();

        let mut warnings = Vec::new();

        // Parse Report/Layout
        let pages = match read_zip_entry(&mut archive, "Report/Layout") {
            Ok(bytes) => {
                let text = decode_pbix_text(&bytes);
                parse_layout_json(&text).unwrap_or_else(|e| {
                    warnings.push(format!("Error al parsear Report/Layout: {e}"));
                    Vec::new()
                })
            }
            Err(_) => {
                warnings.push("No se encontró 'Report/Layout' dentro del archivo PBIX.".to_string());
                Vec::new()
            }
        };

        // Parse DataModelSchema if present (often present in .pbit or some .pbix)
        let mut tables = match read_zip_entry(&mut archive, "DataModelSchema") {
            Ok(bytes) => {
                let text = decode_pbix_text(&bytes);
                parse_data_model_schema(&text).unwrap_or_else(|e| {
                    warnings.push(format!("No se pudo leer DataModelSchema: {e}"));
                    Vec::new()
                })
            }
            Err(_) => Vec::new(),
        };

        if tables.is_empty() {
            // Fallback: infer table/column names from visual fields
            tables = infer_tables_from_pages(&pages);
            if entries.iter().any(|e| e == "DataModel") {
                warnings.push(
                    "El modelo usa formato binario VertiPaq ('DataModel'). En este prototipo se muestran campos inferidos del layout."
                        .to_string(),
                );
            }
        }

        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Sin nombre.pbix".to_string());

        Ok(Self {
            file_name,
            entries,
            pages,
            tables,
            warnings,
        })
    }

    #[allow(dead_code)]
    pub fn sample() -> Self {
        Self {
            file_name: "Ventas_Ejemplo.pbix".to_string(),
            entries: vec![
                "[Content_Types].xml".to_string(),
                "DataModel".to_string(),
                "DiagramLayout".to_string(),
                "Metadata".to_string(),
                "Report/Layout".to_string(),
                "Settings".to_string(),
            ],
            pages: vec![
                ReportPage {
                    name: "ReportSection1".to_string(),
                    display_name: "Resumen Ejecutivo".to_string(),
                    width: 1280.0,
                    height: 720.0,
                    visuals: vec![
                        VisualContainer {
                            id: "v1".to_string(),
                            x: 32.0,
                            y: 28.0,
                            width: 280.0,
                            height: 130.0,
                            visual_type: "card".to_string(),
                            title: Some("Ventas Totales".to_string()),
                            fields: vec!["Ventas.Total".to_string()],
                            bindings: VisualBindings {
                                y_axis: vec![("Ventas.Total".into(), AggFunc::Sum)],
                                ..Default::default()
                            },
                            format: VisualFormat::default(),
                        },
                        VisualContainer {
                            id: "v2".to_string(),
                            x: 336.0,
                            y: 28.0,
                            width: 280.0,
                            height: 130.0,
                            visual_type: "card".to_string(),
                            title: Some("Margen %".to_string()),
                            fields: vec!["Ventas.MargenPct".to_string()],
                            bindings: VisualBindings {
                                y_axis: vec![("Ventas.MargenPct".into(), AggFunc::Average)],
                                ..Default::default()
                            },
                            format: VisualFormat::default(),
                        },
                        VisualContainer {
                            id: "v3".to_string(),
                            x: 640.0,
                            y: 28.0,
                            width: 608.0,
                            height: 130.0,
                            visual_type: "slicer".to_string(),
                            title: Some("Filtro por Año / Región".to_string()),
                            fields: vec!["Calendario.Año".to_string(), "Región.Nombre".to_string()],
                            bindings: VisualBindings {
                                x_axis: Some("Calendario.Año".into()),
                                ..Default::default()
                            },
                            format: VisualFormat::default(),
                        },
                        VisualContainer {
                            id: "v4".to_string(),
                            x: 32.0,
                            y: 184.0,
                            width: 740.0,
                            height: 490.0,
                            visual_type: "clusteredColumnChart".to_string(),
                            title: Some("Ventas por Mes y Categoría".to_string()),
                            fields: vec![
                                "Calendario.Mes".to_string(),
                                "Producto.Categoría".to_string(),
                                "Ventas.Total".to_string(),
                            ],
                            bindings: VisualBindings {
                                x_axis: Some("Calendario.Mes".into()),
                                y_axis: vec![("Ventas.Total".into(), AggFunc::Sum)],
                                legend: Some("Producto.Categoría".into()),
                                ..Default::default()
                            },
                            format: VisualFormat::default(),
                        },
                        VisualContainer {
                            id: "v5".to_string(),
                            x: 796.0,
                            y: 184.0,
                            width: 452.0,
                            height: 490.0,
                            visual_type: "tableEx".to_string(),
                            title: Some("Detalle por Producto".to_string()),
                            fields: vec![
                                "Producto.Nombre".to_string(),
                                "Ventas.Unidades".to_string(),
                                "Ventas.Total".to_string(),
                            ],
                            bindings: VisualBindings {
                                rows: vec![
                                    "Producto.Nombre".into(),
                                    "Ventas.Unidades".into(),
                                    "Ventas.Total".into(),
                                ],
                                ..Default::default()
                            },
                            format: VisualFormat::default(),
                        },
                    ],
                },
                ReportPage {
                    name: "ReportSection2".to_string(),
                    display_name: "Detalle Regional".to_string(),
                    width: 1280.0,
                    height: 720.0,
                    visuals: vec![VisualContainer {
                        id: "v6".to_string(),
                        x: 40.0,
                        y: 40.0,
                        width: 1200.0,
                        height: 640.0,
                        visual_type: "filledMap".to_string(),
                        title: Some("Distribución Geográfica".to_string()),
                        fields: vec!["Región.País".to_string(), "Ventas.Total".to_string()],
                        bindings: VisualBindings {
                            x_axis: Some("Región.País".into()),
                            y_axis: vec![("Ventas.Total".into(), AggFunc::Sum)],
                            ..Default::default()
                        },
                        format: VisualFormat::default(),
                    }],
                },
            ],
            tables: vec![
                DataTable {
                    name: "Ventas".to_string(),
                    columns: vec![
                        "Total".to_string(),
                        "Unidades".to_string(),
                        "MargenPct".to_string(),
                    ],
                },
                DataTable {
                    name: "Producto".to_string(),
                    columns: vec!["Nombre".to_string(), "Categoría".to_string()],
                },
                DataTable {
                    name: "Calendario".to_string(),
                    columns: vec!["Año".to_string(), "Mes".to_string()],
                },
                DataTable {
                    name: "Región".to_string(),
                    columns: vec!["Nombre".to_string(), "País".to_string()],
                },
            ],
            warnings: vec!["Mostrando reporte de ejemplo integrado.".to_string()],
        }
    }
}

fn read_zip_entry(archive: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>, String> {
    let mut entry = archive
        .by_name(name)
        .map_err(|e| format!("Entrada '{name}' no encontrada: {e}"))?;
    let mut buf = Vec::new();
    entry
        .read_to_end(&mut buf)
        .map_err(|e| format!("Error leyendo '{name}': {e}"))?;
    Ok(buf)
}

pub fn parse_layout_json(json_text: &str) -> Result<Vec<ReportPage>, String> {
    let root: Value =
        serde_json::from_str(json_text).map_err(|e| format!("JSON inválido: {e}"))?;
    let sections = root
        .get("sections")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "No se encontró el arreglo 'sections'".to_string())?;

    let mut pages = Vec::with_capacity(sections.len());
    for (idx, sec) in sections.iter().enumerate() {
        let name = sec
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Section")
            .to_string();
        let display_name = sec
            .get("displayName")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("Página {}", idx + 1));

        let width = sec.get("width").and_then(|v| v.as_f64()).unwrap_or(1280.0) as f32;
        let height = sec.get("height").and_then(|v| v.as_f64()).unwrap_or(720.0) as f32;

        let mut visuals = Vec::new();
        if let Some(containers) = sec.get("visualContainers").and_then(|v| v.as_array()) {
            for (v_idx, vc) in containers.iter().enumerate() {
                visuals.push(parse_visual_container(vc, v_idx));
            }
        }

        pages.push(ReportPage {
            name,
            display_name,
            width,
            height,
            visuals,
        });
    }

    Ok(pages)
}

fn parse_visual_container(vc: &Value, index: usize) -> VisualContainer {
    let x = vc.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let y = vc.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let width = vc.get("width").and_then(|v| v.as_f64()).unwrap_or(200.0) as f32;
    let height = vc.get("height").and_then(|v| v.as_f64()).unwrap_or(150.0) as f32;

    let mut visual_type = "visual".to_string();
    let mut title = None;
    let mut fields = Vec::new();
    let mut id = format!("visual_{index}");

    let mut bindings = VisualBindings::default();
    if let Some(config_str) = vc.get("config").and_then(|v| v.as_str()) {
        if let Ok(cfg) = serde_json::from_str::<Value>(config_str) {
            if let Some(name) = cfg.get("name").and_then(|v| v.as_str()) {
                id = name.to_string();
            }
            if let Some(sv) = cfg.get("singleVisual") {
                if let Some(vt) = sv.get("visualType").and_then(|v| v.as_str()) {
                    visual_type = vt.to_string();
                }
                if let Some(t) = extract_title(sv) {
                    title = Some(t);
                }
                if let Some(projections) = sv.get("projections").and_then(|v| v.as_object()) {
                    for (role, arr) in projections {
                        if let Some(items) = arr.as_array() {
                            for item in items {
                                if let Some(qref) = item.get("queryRef").and_then(|v| v.as_str()) {
                                    if !fields.contains(&qref.to_string()) {
                                        fields.push(qref.to_string());
                                    }
                                    match role.as_str() {
                                        "Category" | "X" => {
                                            if bindings.x_axis.is_none() {
                                                bindings.x_axis = Some(qref.to_string());
                                            }
                                        }
                                        "Series" | "Legend" => {
                                            if bindings.legend.is_none() {
                                                bindings.legend = Some(qref.to_string());
                                            }
                                        }
                                        "Rows" => bindings.rows.push(qref.to_string()),
                                        "Columns" => bindings.columns.push(qref.to_string()),
                                        _ => {
                                            bindings.y_axis.push((qref.to_string(), AggFunc::Sum));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    VisualContainer {
        id,
        x,
        y,
        width,
        height,
        visual_type,
        title,
        fields,
        bindings,
        format: VisualFormat::default(),
    }
}

fn extract_title(single_visual: &Value) -> Option<String> {
    let title_arr = single_visual
        .get("vcObjects")?
        .get("title")?
        .as_array()?;
    for item in title_arr {
        if let Some(val) = item
            .get("properties")
            .and_then(|p| p.get("text"))
            .and_then(|t| t.get("expr"))
            .and_then(|e| e.get("Literal"))
            .and_then(|l| l.get("Value"))
            .and_then(|v| v.as_str())
        {
            let cleaned = val.trim_matches('\'').to_string();
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        }
    }
    None
}

fn parse_data_model_schema(json_text: &str) -> Result<Vec<DataTable>, String> {
    let root: Value =
        serde_json::from_str(json_text).map_err(|e| format!("JSON inválido: {e}"))?;
    let tables_arr = root
        .get("model")
        .and_then(|m| m.get("tables"))
        .and_then(|t| t.as_array())
        .ok_or_else(|| "No se encontró 'model.tables'".to_string())?;

    let mut tables = Vec::new();
    for t in tables_arr {
        let name = t
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Tabla")
            .to_string();
        if name.starts_with("DateTableTemplate") || name.starts_with("LocalDateTable") {
            continue;
        }
        let mut columns = Vec::new();
        if let Some(cols) = t.get("columns").and_then(|c| c.as_array()) {
            for c in cols {
                if let Some(cname) = c.get("name").and_then(|v| v.as_str()) {
                    columns.push(cname.to_string());
                }
            }
        }
        tables.push(DataTable { name, columns });
    }
    Ok(tables)
}

fn infer_tables_from_pages(pages: &[ReportPage]) -> Vec<DataTable> {
    use std::collections::BTreeMap;
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for page in pages {
        for v in &page.visuals {
            for f in &v.fields {
                if let Some((table, col)) = f.split_once('.') {
                    let cols = map.entry(table.to_string()).or_default();
                    if !cols.contains(&col.to_string()) {
                        cols.push(col.to_string());
                    }
                }
            }
        }
    }
    map.into_iter()
        .map(|(name, columns)| DataTable { name, columns })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf16le_with_and_without_bom() {
        let with_bom = [0xFF, 0xFE, b'{', 0x00, b'}', 0x00];
        assert_eq!(decode_pbix_text(&with_bom), "{}");

        let without_bom = [b'{', 0x00, b'}', 0x00];
        assert_eq!(decode_pbix_text(&without_bom), "{}");
    }

    #[test]
    fn parses_basic_layout_json() {
        let json = r#"{
            "sections": [{
                "name": "ReportSection1",
                "displayName": "Ventas",
                "width": 1280,
                "height": 720,
                "visualContainers": [{
                    "x": 10,
                    "y": 20,
                    "width": 300,
                    "height": 200,
                    "config": "{\"name\":\"v1\",\"singleVisual\":{\"visualType\":\"card\",\"projections\":{\"Values\":[{\"queryRef\":\"Ventas.Total\"}]}}}"
                }]
            }]
        }"#;

        let pages = parse_layout_json(json).expect("should parse layout");
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].display_name, "Ventas");
        assert_eq!(pages[0].visuals.len(), 1);
        assert_eq!(pages[0].visuals[0].visual_type, "card");
        assert_eq!(pages[0].visuals[0].fields, vec!["Ventas.Total"]);
    }

    #[test]
    fn saves_and_reads_pbix_archive_roundtrip() {
        let path = std::env::temp_dir().join("powerdata_test_roundtrip.pbix");
        let pages = vec![ReportPage {
            name: "ReportSection1".into(),
            display_name: "Resumen".into(),
            width: 1280.0,
            height: 720.0,
            visuals: vec![VisualContainer {
                id: "v1".into(),
                x: 10.0,
                y: 20.0,
                width: 300.0,
                height: 180.0,
                visual_type: "card".into(),
                title: Some("Total Ventas".into()),
                fields: vec!["Ventas.Total".into()],
                bindings: VisualBindings {
                    y_axis: vec![("Ventas.Total".into(), AggFunc::Sum)],
                    ..Default::default()
                },
                format: VisualFormat::default(),
            }],
        }];
        let tables = vec![DataTable {
            name: "Ventas".into(),
            columns: vec!["Producto".into(), "Total".into()],
        }];
        let project_json = r#"{"version":1,"file_name":"test.pbix"}"#;
        save_pbix_archive(&path, &pages, &tables, project_json).unwrap();

        let loaded = PbixDocument::from_file(&path).unwrap();
        assert_eq!(loaded.pages.len(), 1);
        assert_eq!(loaded.pages[0].display_name, "Resumen");
        assert_eq!(loaded.tables.len(), 1);
        assert_eq!(loaded.tables[0].name, "Ventas");
        assert_eq!(read_embedded_project(&path).as_deref(), Some(project_json));

        let _ = std::fs::remove_file(&path);
    }
}

