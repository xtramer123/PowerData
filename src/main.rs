mod data;
mod pbix;
mod ui;

use data::dax::{
    add_calculated_column, dax_function_hints, eval_calculated_table, parse_dax, split_assignment,
    Measure,
};
use data::import::{load_json, SourceSpec};
use data::query::Query;
use data::table::{unique_name, Cardinality, Column, Relationship, Table};
use data::transform::{append_tables, initial_steps, merge_tables, JoinKind};
use data::value::{parse_date, parse_datetime, DataType, Value};
use eframe::egui;
use pbix::{
    AggFunc, DataTable, PbixDocument, ReportPage, VisualBindings, VisualContainer, VisualFormat,
};
use ui::import_dialog::ImportDialog;
use ui::model_view::{render_model_diagram, ModelAction, ModelDiagramState};
use ui::query_editor::QueryEditor;
use ui::table_grid::render_table_grid;
use ui::visual_renderer::{draw_visual, ActiveFilters, VISUAL_CATALOG};

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 820.0])
            .with_title("PowerData - Visor PBIX y Transformación de Datos"),
        ..Default::default()
    };
    eframe::run_native(
        "PowerData",
        options,
        Box::new(|_cc| Ok(Box::new(PowerDataApp::new()))),
    )
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum ThemeMode {
    Dark,
    Light,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum RecentKind {
    Pbix,
    Csv,
    Excel,
    Json,
    Project,
}

impl RecentKind {
    fn as_str(self) -> &'static str {
        match self {
            RecentKind::Pbix => "pbix",
            RecentKind::Csv => "csv",
            RecentKind::Excel => "excel",
            RecentKind::Json => "json",
            RecentKind::Project => "project",
        }
    }

    fn from_str(s: &str) -> Self {
        match s {
            "csv" => RecentKind::Csv,
            "excel" => RecentKind::Excel,
            "json" => RecentKind::Json,
            "project" => RecentKind::Project,
            _ => RecentKind::Pbix,
        }
    }

    fn icon(self) -> &'static str {
        match self {
            RecentKind::Pbix => "📊",
            RecentKind::Csv => "📄",
            RecentKind::Excel => "📗",
            RecentKind::Json => "🧾",
            RecentKind::Project => "💼",
        }
    }
}

#[derive(Clone)]
struct RecentItem {
    path: std::path::PathBuf,
    kind: RecentKind,
}

struct AppSettings {
    theme: ThemeMode,
    high_contrast: bool,
    ui_scale: f32,
    show_start_on_launch: bool,
    recent_files: Vec<RecentItem>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            high_contrast: false,
            ui_scale: 1.0,
            show_start_on_launch: true,
            recent_files: Vec::new(),
        }
    }
}

fn config_file_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
        })?;
    Some(base.join("PowerData").join("settings.json"))
}

impl AppSettings {
    fn load() -> Self {
        let Some(path) = config_file_path() else {
            return Self::default();
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Self::default();
        };
        let theme = if val.get("theme").and_then(|v| v.as_str()) == Some("light") {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        let high_contrast = val
            .get("high_contrast")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let ui_scale = val
            .get("ui_scale")
            .and_then(|v| v.as_f64())
            .map(|f| (f as f32).clamp(1.0, 2.0))
            .unwrap_or(1.0);
        let show_start_on_launch = val
            .get("show_start_on_launch")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let recent_files = val
            .get("recent_files")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        let p = item.get("path")?.as_str()?;
                        let k = item.get("kind").and_then(|v| v.as_str()).unwrap_or("pbix");
                        Some(RecentItem {
                            path: std::path::PathBuf::from(p),
                            kind: RecentKind::from_str(k),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            theme,
            high_contrast,
            ui_scale,
            show_start_on_launch,
            recent_files,
        }
    }

    fn save(&self) {
        let Some(path) = config_file_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let recents: Vec<serde_json::Value> = self
            .recent_files
            .iter()
            .map(|r| {
                serde_json::json!({
                    "path": r.path.to_string_lossy(),
                    "kind": r.kind.as_str(),
                })
            })
            .collect();
        let json = serde_json::json!({
            "theme": if self.theme == ThemeMode::Light { "light" } else { "dark" },
            "high_contrast": self.high_contrast,
            "ui_scale": self.ui_scale,
            "show_start_on_launch": self.show_start_on_launch,
            "recent_files": recents,
        });
        if let Ok(s) = serde_json::to_string_pretty(&json) {
            let _ = std::fs::write(path, s);
        }
    }

    fn push_recent(&mut self, path: std::path::PathBuf, kind: RecentKind) {
        self.recent_files.retain(|r| r.path != path);
        self.recent_files.insert(0, RecentItem { path, kind });
        self.recent_files.truncate(10);
        self.save();
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum ViewMode {
    Report,
    Data,
    Model,
}

enum DaxKind {
    Measure,
    Column,
    Table,
}

struct DaxModal {
    kind: DaxKind,
    target_table: String,
    formula: String,
    error: Option<String>,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum CombineMode {
    Merge,
    Append,
}

struct CombineModal {
    mode: CombineMode,
    left_table: String,
    right_table: String,
    left_col: String,
    right_col: String,
    join_kind: JoinKind,
    new_name: String,
    error: Option<String>,
}

struct PowerDataApp {
    doc: PbixDocument,
    view_mode: ViewMode,
    active_page: usize,
    selected_visual: Option<String>,
    status_error: Option<String>,
    queries: Vec<Query>,
    loaded_tables: Vec<Table>,
    dax_tables: Vec<Table>,
    measures: Vec<Measure>,
    active_data_table: usize,
    import_dialog: Option<ImportDialog>,
    query_editor: Option<QueryEditor>,
    model_state: ModelDiagramState,
    next_visual_seq: usize,
    active_filters: ActiveFilters,
    renaming_page: Option<(usize, String)>,
    dax_modal: Option<DaxModal>,
    combine_modal: Option<CombineModal>,
    settings: AppSettings,
    theme_applied: Option<(ThemeMode, bool, i32)>,
    show_start_screen: bool,
    show_settings_modal: bool,
}

impl PowerDataApp {
    fn new() -> Self {
        let settings = AppSettings::load();
        let show_start_screen = settings.show_start_on_launch;
        Self {
            doc: PbixDocument {
                file_name: "NuevoProyecto.pbix".into(),
                pages: vec![ReportPage {
                    name: "ReportSection1".into(),
                    display_name: "Página 1".into(),
                    width: 1280.0,
                    height: 720.0,
                    visuals: Vec::new(),
                }],
                tables: Vec::new(),
                entries: Vec::new(),
                warnings: Vec::new(),
            },
            view_mode: ViewMode::Report,
            active_page: 0,
            selected_visual: None,
            status_error: None,
            queries: Vec::new(),
            loaded_tables: Vec::new(),
            dax_tables: Vec::new(),
            measures: Vec::new(),
            active_data_table: 0,
            import_dialog: None,
            query_editor: None,
            model_state: ModelDiagramState::default(),
            next_visual_seq: 1,
            active_filters: ActiveFilters::new(),
            renaming_page: None,
            dax_modal: None,
            combine_modal: None,
            settings,
            theme_applied: None,
            show_start_screen,
            show_settings_modal: false,
        }
    }

    fn new_blank_project(&mut self) {
        self.doc = PbixDocument {
            file_name: "NuevoProyecto.pbix".into(),
            pages: vec![ReportPage {
                name: "ReportSection1".into(),
                display_name: "Página 1".into(),
                width: 1280.0,
                height: 720.0,
                visuals: Vec::new(),
            }],
            tables: Vec::new(),
            entries: Vec::new(),
            warnings: Vec::new(),
        };
        self.queries.clear();
        self.loaded_tables.clear();
        self.dax_tables.clear();
        self.measures.clear();
        self.active_page = 0;
        self.active_data_table = 0;
        self.selected_visual = None;
        self.status_error = None;
        self.active_filters.clear();
        self.model_state.positions.clear();
        self.model_state.relationships.clear();
        self.view_mode = ViewMode::Report;
        self.show_start_screen = false;
    }

    fn load_pbix_path(&mut self, path: &std::path::Path) {
        // If this .pbix was saved by PowerData, restore the full multi-table project!
        if let Some(project_json) = pbix::read_embedded_project(path) {
            if self.deserialize_project_json(&project_json).is_ok() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    self.doc.file_name = name.to_string();
                }
                self.status_error = None;
                self.show_start_screen = false;
                self.settings
                    .push_recent(path.to_path_buf(), RecentKind::Pbix);
                return;
            }
        }
        match PbixDocument::from_file(path) {
            Ok(doc) => {
                self.doc = doc;
                self.queries.clear();
                self.loaded_tables.clear();
                self.dax_tables.clear();
                self.measures.clear();
                self.active_page = 0;
                self.selected_visual = None;
                self.status_error = None;
                self.active_filters.clear();
                self.model_state.positions.clear();
                self.model_state.relationships.clear();
                self.show_start_screen = false;
                self.settings
                    .push_recent(path.to_path_buf(), RecentKind::Pbix);
            }
            Err(err) => {
                self.status_error = Some(err);
            }
        }
    }

    fn open_pbix_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Power BI", &["pbix", "pbit"])
            .pick_file()
        {
            self.load_pbix_path(&path);
        }
    }

    fn open_csv_path(&mut self, path: std::path::PathBuf) {
        match ImportDialog::open_csv(path) {
            Ok(dlg) => {
                self.import_dialog = Some(dlg);
                self.status_error = None;
                self.show_start_screen = false;
            }
            Err(err) => self.status_error = Some(err),
        }
    }

    fn open_csv_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Texto / CSV", &["csv", "tsv", "txt"])
            .pick_file()
        {
            self.open_csv_path(path);
        }
    }

    fn open_excel_path(&mut self, path: std::path::PathBuf) {
        match ImportDialog::open_excel(path) {
            Ok(dlg) => {
                self.import_dialog = Some(dlg);
                self.status_error = None;
                self.show_start_screen = false;
            }
            Err(err) => self.status_error = Some(err),
        }
    }

    fn open_excel_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Libro de Excel", &["xlsx", "xls", "xlsm", "xlsb", "ods"])
            .pick_file()
        {
            self.open_excel_path(path);
        }
    }

    fn open_json_path(&mut self, path: std::path::PathBuf) {
        match load_json(&path) {
            Ok(base) => {
                let steps = initial_steps(&base, false);
                let q = Query::new(base.name.clone(), SourceSpec::Json { path }, base, steps);
                self.add_queries(vec![q], true);
                self.status_error = None;
                self.show_start_screen = false;
            }
            Err(err) => self.status_error = Some(err),
        }
    }

    fn open_json_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON", &["json"])
            .pick_file()
        {
            self.open_json_path(path);
        }
    }

    fn save_project_dialog(&mut self) {
        let prefer_pbix = self.doc.file_name.to_lowercase().ends_with(".pbix")
            && self.doc.file_name != "NuevoProyecto.pbix";
        self.save_project_dialog_with_ext(prefer_pbix);
    }

    fn save_project_dialog_with_ext(&mut self, default_pbix: bool) {
        let stem = self
            .doc
            .file_name
            .strip_suffix(".pdata")
            .or_else(|| self.doc.file_name.strip_suffix(".pbix"))
            .or_else(|| self.doc.file_name.strip_suffix(".pbit"))
            .unwrap_or(&self.doc.file_name);
        let ext = if default_pbix { "pbix" } else { "pdata" };
        let default_name = format!("{stem}.{ext}");

        let mut dlg = rfd::FileDialog::new().set_file_name(&default_name);
        if default_pbix {
            dlg = dlg
                .add_filter("Archivo Power BI (.pbix)", &["pbix"])
                .add_filter("Proyecto PowerData (.pdata)", &["pdata"]);
        } else {
            dlg = dlg
                .add_filter("Proyecto PowerData (.pdata)", &["pdata"])
                .add_filter("Archivo Power BI (.pbix)", &["pbix"]);
        }

        if let Some(mut path) = dlg.save_file() {
            if path.extension().is_none() {
                path.set_extension(ext);
            }
            let is_pbix = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pbix"));

            let res = self.serialize_project_json().and_then(|json| {
                if is_pbix {
                    let field_tables = self.all_field_tables();
                    pbix::save_pbix_archive(&path, &self.doc.pages, &field_tables, &json)
                } else {
                    std::fs::write(&path, json)
                        .map_err(|e| format!("No se pudo guardar el proyecto: {e}"))
                }
            });

            match res {
                Ok(()) => {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        self.doc.file_name = name.to_string();
                    }
                    self.status_error = None;
                    let kind = if is_pbix {
                        RecentKind::Pbix
                    } else {
                        RecentKind::Project
                    };
                    self.settings.push_recent(path, kind);
                }
                Err(err) => self.status_error = Some(err),
            }
        }
    }

    fn open_project_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Proyecto PowerData / Power BI", &["pdata", "pbix"])
            .pick_file()
        {
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pbix"))
            {
                self.load_pbix_path(&path);
            } else {
                self.load_project_path(&path);
            }
        }
    }

    fn load_project_path(&mut self, path: &std::path::Path) {
        let Ok(text) = std::fs::read_to_string(path) else {
            self.status_error = Some("No se pudo leer el archivo .pdata".into());
            return;
        };
        match self.deserialize_project_json(&text) {
            Ok(()) => {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    self.doc.file_name = name.to_string();
                }
                self.status_error = None;
                self.show_start_screen = false;
                self.settings
                    .push_recent(path.to_path_buf(), RecentKind::Project);
            }
            Err(err) => self.status_error = Some(err),
        }
    }

    fn serialize_project_json(&self) -> Result<String, String> {
        let pages: Vec<serde_json::Value> = self
            .doc
            .pages
            .iter()
            .map(|p| {
                let visuals: Vec<serde_json::Value> = p
                    .visuals
                    .iter()
                    .map(|v| {
                        let y_axis: Vec<serde_json::Value> = v
                            .bindings
                            .y_axis
                            .iter()
                            .map(|(q, a)| serde_json::json!({ "field": q, "agg": agg_to_str(*a) }))
                            .collect();
                        serde_json::json!({
                            "id": v.id,
                            "visual_type": v.visual_type,
                            "title": v.title,
                            "x": v.x,
                            "y": v.y,
                            "width": v.width,
                            "height": v.height,
                            "bindings": {
                                "x_axis": v.bindings.x_axis,
                                "y_axis": y_axis,
                                "legend": v.bindings.legend,
                                "rows": v.bindings.rows,
                                "columns": v.bindings.columns,
                            },
                            "format": {
                                "show_title": v.format.show_title,
                                "show_labels": v.format.show_labels,
                                "accent_color": v.format.accent_color,
                            }
                        })
                    })
                    .collect();
                serde_json::json!({
                    "name": p.name,
                    "display_name": p.display_name,
                    "width": p.width,
                    "height": p.height,
                    "visuals": visuals,
                })
            })
            .collect();

        let tables: Vec<serde_json::Value> = self
            .loaded_tables
            .iter()
            .map(|t| {
                let cols: Vec<serde_json::Value> = t
                    .columns
                    .iter()
                    .map(|c| {
                        let vals: Vec<serde_json::Value> =
                            c.values.iter().map(encode_value_json).collect();
                        serde_json::json!({
                            "name": c.name,
                            "dtype": dtype_to_str(c.dtype),
                            "values": vals,
                        })
                    })
                    .collect();
                serde_json::json!({ "name": t.name, "columns": cols })
            })
            .collect();

        let measures: Vec<serde_json::Value> = self
            .measures
            .iter()
            .map(|m| {
                serde_json::json!({
                    "table": m.table,
                    "name": m.name,
                    "expression": m.expression,
                })
            })
            .collect();

        let rels: Vec<serde_json::Value> = self
            .model_state
            .relationships
            .iter()
            .map(|r| {
                serde_json::json!({
                    "from_table": r.from_table,
                    "from_col": r.from_col,
                    "to_table": r.to_table,
                    "to_col": r.to_col,
                    "cardinality": match r.cardinality {
                        Cardinality::ManyToOne => "m2o",
                        Cardinality::OneToOne => "o2o",
                        Cardinality::OneToMany => "o2m",
                    }
                })
            })
            .collect();

        let root = serde_json::json!({
            "version": 1,
            "file_name": self.doc.file_name,
            "pages": pages,
            "tables": tables,
            "measures": measures,
            "relationships": rels,
        });
        serde_json::to_string_pretty(&root).map_err(|e| format!("Error al serializar: {e}"))
    }

    fn deserialize_project_json(&mut self, text: &str) -> Result<(), String> {
        let root: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("Archivo .pdata inválido: {e}"))?;
        let file_name = root
            .get("file_name")
            .and_then(|v| v.as_str())
            .unwrap_or("Proyecto.pdata")
            .to_string();

        let mut pages = Vec::new();
        if let Some(arr) = root.get("pages").and_then(|v| v.as_array()) {
            for p in arr {
                let mut visuals = Vec::new();
                if let Some(vs) = p.get("visuals").and_then(|v| v.as_array()) {
                    for v in vs {
                        let b = v.get("bindings");
                        let y_axis = b
                            .and_then(|b| b.get("y_axis"))
                            .and_then(|y| y.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|item| {
                                        let f = item.get("field")?.as_str()?.to_string();
                                        let a = item
                                            .get("agg")
                                            .and_then(|s| s.as_str())
                                            .map(str_to_agg)
                                            .unwrap_or(AggFunc::Sum);
                                        Some((f, a))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let fmt = v.get("format");
                        let accent = fmt
                            .and_then(|f| f.get("accent_color"))
                            .and_then(|c| c.as_array())
                            .and_then(|a| {
                                if a.len() == 3 {
                                    Some([
                                        a[0].as_u64()? as u8,
                                        a[1].as_u64()? as u8,
                                        a[2].as_u64()? as u8,
                                    ])
                                } else {
                                    None
                                }
                            })
                            .unwrap_or([17, 141, 255]);
                        visuals.push(VisualContainer {
                            id: v.get("id").and_then(|x| x.as_str()).unwrap_or("v").to_string(),
                            visual_type: v
                                .get("visual_type")
                                .and_then(|x| x.as_str())
                                .unwrap_or("card")
                                .to_string(),
                            title: v.get("title").and_then(|x| x.as_str()).map(String::from),
                            x: v.get("x").and_then(|x| x.as_f64()).unwrap_or(40.0) as f32,
                            y: v.get("y").and_then(|x| x.as_f64()).unwrap_or(40.0) as f32,
                            width: v.get("width").and_then(|x| x.as_f64()).unwrap_or(320.0) as f32,
                            height: v.get("height").and_then(|x| x.as_f64()).unwrap_or(200.0) as f32,
                            fields: Vec::new(),
                            bindings: VisualBindings {
                                x_axis: b
                                    .and_then(|b| b.get("x_axis"))
                                    .and_then(|x| x.as_str())
                                    .map(String::from),
                                y_axis,
                                legend: b
                                    .and_then(|b| b.get("legend"))
                                    .and_then(|x| x.as_str())
                                    .map(String::from),
                                rows: str_array(b.and_then(|b| b.get("rows"))),
                                columns: str_array(b.and_then(|b| b.get("columns"))),
                            },
                            format: VisualFormat {
                                show_title: fmt
                                    .and_then(|f| f.get("show_title"))
                                    .and_then(|x| x.as_bool())
                                    .unwrap_or(true),
                                show_labels: fmt
                                    .and_then(|f| f.get("show_labels"))
                                    .and_then(|x| x.as_bool())
                                    .unwrap_or(true),
                                accent_color: accent,
                            },
                        });
                    }
                }
                pages.push(ReportPage {
                    name: p
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("ReportSection1")
                        .to_string(),
                    display_name: p
                        .get("display_name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("Página 1")
                        .to_string(),
                    width: p.get("width").and_then(|x| x.as_f64()).unwrap_or(1280.0) as f32,
                    height: p.get("height").and_then(|x| x.as_f64()).unwrap_or(720.0) as f32,
                    visuals,
                });
            }
        }
        if pages.is_empty() {
            pages.push(ReportPage {
                name: "ReportSection1".into(),
                display_name: "Página 1".into(),
                width: 1280.0,
                height: 720.0,
                visuals: Vec::new(),
            });
        }

        let mut loaded = Vec::new();
        if let Some(t_arr) = root.get("tables").and_then(|v| v.as_array()) {
            for t in t_arr {
                let tname = t.get("name").and_then(|x| x.as_str()).unwrap_or("Tabla");
                let mut cols = Vec::new();
                if let Some(c_arr) = t.get("columns").and_then(|v| v.as_array()) {
                    for c in c_arr {
                        let cname = c.get("name").and_then(|x| x.as_str()).unwrap_or("Col");
                        let dtype = c
                            .get("dtype")
                            .and_then(|x| x.as_str())
                            .map(str_to_dtype)
                            .unwrap_or(DataType::Text);
                        let vals = c
                            .get("values")
                            .and_then(|v| v.as_array())
                            .map(|arr| arr.iter().map(decode_value_json).collect())
                            .unwrap_or_default();
                        cols.push(Column::new(cname, dtype, vals));
                    }
                }
                loaded.push(Table::new(tname, cols));
            }
        }

        let mut measures = Vec::new();
        if let Some(m_arr) = root.get("measures").and_then(|v| v.as_array()) {
            for m in m_arr {
                if let (Some(t), Some(n), Some(e)) = (
                    m.get("table").and_then(|x| x.as_str()),
                    m.get("name").and_then(|x| x.as_str()),
                    m.get("expression").and_then(|x| x.as_str()),
                ) {
                    measures.push(Measure {
                        table: t.to_string(),
                        name: n.to_string(),
                        expression: e.to_string(),
                    });
                }
            }
        }

        let mut relationships = Vec::new();
        if let Some(r_arr) = root.get("relationships").and_then(|v| v.as_array()) {
            for r in r_arr {
                if let (Some(ft), Some(fc), Some(tt), Some(tc)) = (
                    r.get("from_table").and_then(|x| x.as_str()),
                    r.get("from_col").and_then(|x| x.as_str()),
                    r.get("to_table").and_then(|x| x.as_str()),
                    r.get("to_col").and_then(|x| x.as_str()),
                ) {
                    let card = match r.get("cardinality").and_then(|x| x.as_str()) {
                        Some("o2o") => Cardinality::OneToOne,
                        Some("o2m") => Cardinality::OneToMany,
                        _ => Cardinality::ManyToOne,
                    };
                    relationships.push(Relationship {
                        from_table: ft.to_string(),
                        from_col: fc.to_string(),
                        to_table: tt.to_string(),
                        to_col: tc.to_string(),
                        cardinality: card,
                    });
                }
            }
        }

        self.doc = PbixDocument {
            file_name,
            pages,
            tables: Vec::new(),
            entries: Vec::new(),
            warnings: Vec::new(),
        };
        self.queries.clear();
        self.dax_tables = loaded;
        self.apply_queries();
        self.measures = measures;
        self.model_state = ModelDiagramState::default();
        self.model_state.relationships = relationships;
        self.active_page = 0;
        self.selected_visual = None;
        self.active_filters.clear();
        Ok(())
    }

    fn export_table_csv_dialog(&mut self, table_idx: usize) {
        let Some(table) = self.loaded_tables.get(table_idx) else {
            return;
        };
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(&format!("{}.csv", table.name))
            .add_filter("CSV (UTF-8)", &["csv"])
            .save_file()
        {
            match table.to_csv().and_then(|csv| {
                std::fs::write(&path, csv)
                    .map_err(|e| format!("No se pudo guardar el archivo CSV: {e}"))
            }) {
                Ok(()) => self.status_error = None,
                Err(err) => self.status_error = Some(err),
            }
        }
    }

    fn apply_queries(&mut self) {
        let mut tables = Vec::with_capacity(self.queries.len());
        let mut first_err = None;
        for q in &self.queries {
            match q.evaluate_all() {
                Ok(t) => tables.push(t),
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(format!(
                            "Error en consulta '{}' (paso {}): {}",
                            q.name, e.step, e.message
                        ));
                    }
                }
            }
        }
        tables.extend(self.dax_tables.iter().cloned());
        self.loaded_tables = tables;
        if self.active_data_table >= self.loaded_tables.len() {
            self.active_data_table = self.loaded_tables.len().saturating_sub(1);
        }
        self.status_error = first_err;
    }

    fn add_queries(&mut self, incoming: Vec<Query>, open_editor: bool) {
        let mut first_idx = self.queries.len();
        for mut q in incoming {
            let name = unique_name(&q.name, |n| {
                self.queries.iter().any(|x| x.name == n)
                    || self.dax_tables.iter().any(|x| x.name == n)
            });
            q.name = name;
            self.queries.push(q);
        }
        if first_idx >= self.queries.len() {
            first_idx = self.queries.len().saturating_sub(1);
        }
        if open_editor && !self.queries.is_empty() {
            self.query_editor = Some(QueryEditor::new(self.queries.clone(), first_idx));
        } else {
            self.apply_queries();
            if !self.loaded_tables.is_empty() {
                self.active_data_table = self.loaded_tables.len() - 1;
                self.view_mode = ViewMode::Data;
            }
        }
    }

    fn all_field_tables(&self) -> Vec<DataTable> {
        let mut out: Vec<DataTable> = self
            .loaded_tables
            .iter()
            .map(|t| DataTable {
                name: t.name.clone(),
                columns: t.column_names(),
            })
            .collect();
        for t in &self.doc.tables {
            if !out.iter().any(|x| x.name == t.name) {
                out.push(t.clone());
            }
        }
        for m in &self.measures {
            if let Some(t) = out.iter_mut().find(|x| x.name == m.table) {
                if !t.columns.contains(&m.name) {
                    t.columns.push(m.name.clone());
                }
            }
        }
        out
    }
}

impl eframe::App for PowerDataApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_theme(ctx);
        self.handle_keyboard_shortcuts(ctx);

        // Start screen (Menú inicial)
        if self.show_start_screen {
            self.render_start_screen(ctx);
            if let Some(dlg) = &mut self.import_dialog {
                if let Some(result) = dlg.show(ctx) {
                    self.import_dialog = None;
                    if let Some(res) = result {
                        self.add_queries(res.queries, res.open_editor);
                    }
                }
            }
            self.show_settings_modal(ctx);
            return;
        }

        // If Power Query Editor is open, it takes over the window (just like Power BI Desktop)
        if let Some(editor) = &mut self.query_editor {
            if let Some(apply) = editor.show(ctx) {
                if apply {
                    self.queries = editor.queries.clone();
                    self.apply_queries();
                    if !self.loaded_tables.is_empty() {
                        self.view_mode = ViewMode::Data;
                    }
                }
                self.query_editor = None;
            }
            return;
        }

        // Top Ribbon (Power BI style)
        egui::TopBottomPanel::top("ribbon")
            .exact_height(48.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(8.0);
                    ui.colored_label(
                        self.brand_color(),
                        egui::RichText::new("PowerData").strong().size(18.0),
                    );
                    ui.separator();

                    if ui
                        .button("🏠 Inicio")
                        .on_hover_text("Volver al menú inicial")
                        .clicked()
                    {
                        self.show_start_screen = true;
                    }

                    ui.menu_button("📂 Abrir", |ui| {
                        if ui.button("💼 Proyecto PowerData (.pdata)...").clicked() {
                            ui.close_menu();
                            self.open_project_dialog();
                        }
                        if ui.button("📊 Archivo Power BI (.pbix / .pbit)...").clicked() {
                            ui.close_menu();
                            self.open_pbix_dialog();
                        }
                    });

                    ui.menu_button("💾 Guardar", |ui| {
                        if ui.button("💼 Guardar como Proyecto (.pdata)...").clicked() {
                            ui.close_menu();
                            self.save_project_dialog_with_ext(false);
                        }
                        if ui.button("📊 Guardar como Power BI (.pbix)...").clicked() {
                            ui.close_menu();
                            self.save_project_dialog_with_ext(true);
                        }
                    });

                    ui.menu_button("📥 Obtener datos", |ui| {
                        if ui.button("📄 Texto o CSV...").clicked() {
                            ui.close_menu();
                            self.open_csv_dialog();
                        }
                        if ui.button("📊 Libro de Excel...").clicked() {
                            ui.close_menu();
                            self.open_excel_dialog();
                        }
                        if ui.button("🧾 Archivo JSON...").clicked() {
                            ui.close_menu();
                            self.open_json_dialog();
                        }
                        ui.separator();
                        if ui.button("📝 Especificar datos (Pegar)...").clicked() {
                            ui.close_menu();
                            self.import_dialog = Some(ImportDialog::open_manual());
                        }
                    });

                    if ui
                        .add_enabled(
                            self.loaded_tables.len() >= 2,
                            egui::Button::new("🔗 Combinar"),
                        )
                        .on_hover_text("Combinar (JOIN) o Anexar (UNION) tablas")
                        .clicked()
                    {
                        let t0 = self.loaded_tables[0].name.clone();
                        let t1 = self.loaded_tables[1].name.clone();
                        let c0 = self.first_col_of(&t0);
                        let c1 = self.first_col_of(&t1);
                        self.combine_modal = Some(CombineModal {
                            mode: CombineMode::Merge,
                            left_table: t0,
                            right_table: t1,
                            left_col: c0,
                            right_col: c1,
                            join_kind: JoinKind::LeftOuter,
                            new_name: "TablaCombinada".into(),
                            error: None,
                        });
                    }

                    if ui
                        .add_enabled(
                            !self.queries.is_empty(),
                            egui::Button::new("⚙ Transformar datos"),
                        )
                        .clicked()
                    {
                        self.query_editor = Some(QueryEditor::new(
                            self.queries.clone(),
                            self.active_data_table,
                        ));
                    }

                    if ui
                        .add_enabled(!self.queries.is_empty(), egui::Button::new("🔄 Actualizar"))
                        .clicked()
                    {
                        for q in &mut self.queries {
                            let _ = q.refresh();
                        }
                        self.apply_queries();
                    }

                    if ui.button("📐 Medida DAX").clicked() {
                        let tname = field_tables_first(&self.loaded_tables, &self.doc.tables);
                        self.dax_modal = Some(DaxModal {
                            kind: DaxKind::Measure,
                            target_table: tname.clone(),
                            formula: format!("Total = SUM({tname}[Columna])"),
                            error: None,
                        });
                    }

                    if ui.button("📊 Tabla DAX").clicked() {
                        self.dax_modal = Some(DaxModal {
                            kind: DaxKind::Table,
                            target_table: String::new(),
                            formula: "Calendario = CALENDAR(DATE(2024,1,1), DATE(2024,12,31))".into(),
                            error: None,
                        });
                    }

                    ui.separator();
                    ui.label(egui::RichText::new(&self.doc.file_name).strong());

                    if let Some(err) = &self.status_error {
                        ui.separator();
                        ui.colored_label(err_color(ui), err);
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(8.0);
                        if ui
                            .button("⚙ Config")
                            .on_hover_text("Configuración de apariencia e inicio")
                            .clicked()
                        {
                            self.show_settings_modal = true;
                        }
                        let theme_lbl = match self.settings.theme {
                            ThemeMode::Dark => "☀ Claro",
                            ThemeMode::Light => "🌙 Oscuro",
                        };
                        if ui
                            .button(theme_lbl)
                            .on_hover_text("Cambiar entre modo claro y oscuro")
                            .clicked()
                        {
                            self.settings.theme = match self.settings.theme {
                                ThemeMode::Dark => ThemeMode::Light,
                                ThemeMode::Light => ThemeMode::Dark,
                            };
                            self.settings.save();
                        }
                    });
                });
            });

        // Left Rail (Report / Data / Model)
        egui::SidePanel::left("left_rail")
            .exact_width(88.0)
            .resizable(false)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(12.0);
                    let rail_size = egui::vec2(74.0, 56.0);
                    let sel_fg = self.selected_text_color();
                    let rail_text = |lbl: &str, active: bool| {
                        let rt = egui::RichText::new(lbl).size(13.5);
                        if active {
                            rt.strong().color(sel_fg)
                        } else {
                            rt
                        }
                    };
                    if ui
                        .add_sized(
                            rail_size,
                            egui::Button::new(rail_text("📊\nInforme", self.view_mode == ViewMode::Report))
                                .selected(self.view_mode == ViewMode::Report),
                        )
                        .on_hover_text("Vista de Informe (Ctrl+1)")
                        .clicked()
                    {
                        self.view_mode = ViewMode::Report;
                    }
                    ui.add_space(10.0);
                    if ui
                        .add_sized(
                            rail_size,
                            egui::Button::new(rail_text("📋\nDatos", self.view_mode == ViewMode::Data))
                                .selected(self.view_mode == ViewMode::Data),
                        )
                        .on_hover_text("Vista de Datos (Ctrl+2)")
                        .clicked()
                    {
                        self.view_mode = ViewMode::Data;
                    }
                    ui.add_space(10.0);
                    if ui
                        .add_sized(
                            rail_size,
                            egui::Button::new(rail_text("🔗\nModelo", self.view_mode == ViewMode::Model))
                                .selected(self.view_mode == ViewMode::Model),
                        )
                        .on_hover_text("Vista de Modelo ER (Ctrl+3)")
                        .clicked()
                    {
                        self.view_mode = ViewMode::Model;
                    }
                });
            });

        // Right Panels: Fields + Visualizations
        let field_tables = self.all_field_tables();
        egui::SidePanel::right("right_panels")
            .default_width(310.0)
            .min_width(260.0)
            .show(ctx, |ui| {
                ui.heading("Campos");
                ui.separator();
                let fields_max_h = if self.view_mode == ViewMode::Report && self.selected_visual.is_some() {
                    165.0
                } else {
                    240.0
                };
                egui::ScrollArea::vertical()
                    .id_salt("fields_scroll")
                    .max_height(fields_max_h)
                    .show(ui, |ui| {
                        if field_tables.is_empty() {
                            ui.weak("No se detectaron tablas.");
                        } else {
                            let mut open_query_idx: Option<usize> = None;
                            let mut refresh_query_idx: Option<usize> = None;
                            let mut export_table_idx: Option<usize> = None;
                            let mut delete_table_name: Option<String> = None;
                            let mut delete_measure: Option<(String, String)> = None;
                            for table in &field_tables {
                                let hdr = egui::CollapsingHeader::new(format!("🗂 {}", table.name))
                                    .default_open(true)
                                    .show(ui, |ui| {
                                        for col in &table.columns {
                                            let is_m = self
                                                .measures
                                                .iter()
                                                .any(|m| m.table == table.name && &m.name == col);
                                            let prefix = if is_m { "  📐" } else { "  •" };
                                            let lbl = ui.label(format!("{prefix} {col}"));
                                            if is_m {
                                                lbl.context_menu(|ui| {
                                                    if ui.button("🗑 Eliminar medida").clicked() {
                                                        delete_measure = Some((
                                                            table.name.clone(),
                                                            col.clone(),
                                                        ));
                                                        ui.close_menu();
                                                    }
                                                });
                                            }
                                        }
                                    });
                                hdr.header_response.context_menu(|ui| {
                                    let first_col = table
                                        .columns
                                        .first()
                                        .cloned()
                                        .unwrap_or_else(|| "Columna".into());
                                    if ui.button("📐 Nueva medida (DAX)...").clicked() {
                                        self.dax_modal = Some(DaxModal {
                                            kind: DaxKind::Measure,
                                            target_table: table.name.clone(),
                                            formula: format!(
                                                "Total {first_col} = SUM({}[{first_col}])",
                                                table.name
                                            ),
                                            error: None,
                                        });
                                        ui.close_menu();
                                    }
                                    if ui.button("➕ Nueva columna (DAX)...").clicked() {
                                        self.dax_modal = Some(DaxModal {
                                            kind: DaxKind::Column,
                                            target_table: table.name.clone(),
                                            formula: format!(
                                                "NuevaColumna = IF({}[{first_col}] <> BLANK(), \"OK\", \"Vacío\")",
                                                table.name
                                            ),
                                            error: None,
                                        });
                                        ui.close_menu();
                                    }
                                    if ui.button("📊 Nueva tabla (DAX)...").clicked() {
                                        self.dax_modal = Some(DaxModal {
                                            kind: DaxKind::Table,
                                            target_table: table.name.clone(),
                                            formula: format!(
                                                "Resumen_{} = SUMMARIZE({}, {}[{first_col}], \"Conteo\", COUNTROWS({}))",
                                                table.name, table.name, table.name, table.name
                                            ),
                                            error: None,
                                        });
                                        ui.close_menu();
                                    }
                                    if let Some(ti) =
                                        self.loaded_tables.iter().position(|t| t.name == table.name)
                                    {
                                        ui.separator();
                                        if ui.button("💾 Exportar a CSV...").clicked() {
                                            export_table_idx = Some(ti);
                                            ui.close_menu();
                                        }
                                    }
                                    if let Some(qi) =
                                        self.queries.iter().position(|q| q.name == table.name)
                                    {
                                        if ui.button("⚙ Editar consulta (Power Query)").clicked() {
                                            open_query_idx = Some(qi);
                                            ui.close_menu();
                                        }
                                        if ui.button("🔄 Actualizar datos").clicked() {
                                            refresh_query_idx = Some(qi);
                                            ui.close_menu();
                                        }
                                    }
                                    let is_user_table = self.queries.iter().any(|q| q.name == table.name)
                                        || self.dax_tables.iter().any(|t| t.name == table.name);
                                    if is_user_table {
                                        ui.separator();
                                        if ui.button("🗑 Eliminar tabla").clicked() {
                                            delete_table_name = Some(table.name.clone());
                                            ui.close_menu();
                                        }
                                    }
                                });
                            }
                            if let Some(qi) = open_query_idx {
                                self.query_editor =
                                    Some(QueryEditor::new(self.queries.clone(), qi));
                            }
                            if let Some(qi) = refresh_query_idx {
                                if let Some(q) = self.queries.get_mut(qi) {
                                    let _ = q.refresh();
                                }
                                self.apply_queries();
                            }
                            if let Some(ti) = export_table_idx {
                                self.export_table_csv_dialog(ti);
                            }
                            if let Some(tname) = delete_table_name {
                                self.queries.retain(|q| q.name != tname);
                                self.dax_tables.retain(|t| t.name != tname);
                                self.measures.retain(|m| m.table != tname);
                                self.apply_queries();
                            }
                            if let Some((tname, mname)) = delete_measure {
                                self.measures
                                    .retain(|m| !(m.table == tname && m.name == mname));
                            }
                        }
                    });

                ui.add_space(8.0);
                match self.view_mode {
                    ViewMode::Report => {
                        ui.heading("Visualizaciones");
                        ui.separator();
                        self.render_visual_inspector(ui, &field_tables);
                    }
                    ViewMode::Data => {
                        ui.heading("Herramientas de Tabla");
                        ui.separator();
                        self.render_data_inspector(ui);
                    }
                    ViewMode::Model => {
                        ui.heading("Modelo y Relaciones");
                        ui.separator();
                        self.render_model_inspector(ui, &field_tables);
                    }
                }
            });

        // Bottom Page Tabs (only in Report mode)
        if self.view_mode == ViewMode::Report {
            egui::TopBottomPanel::bottom("page_tabs")
                .exact_height(38.0)
                .show(ctx, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.add_space(8.0);
                        let page_count = self.doc.pages.len();
                        let mut delete_page: Option<usize> = None;
                        let mut duplicate_page: Option<usize> = None;
                        for (idx, page) in self.doc.pages.iter().enumerate() {
                            if let Some((r_idx, buf)) = &mut self.renaming_page {
                                if *r_idx == idx {
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(buf).desired_width(110.0),
                                    );
                                    if resp.lost_focus()
                                        || ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    {
                                        if !buf.trim().is_empty() {
                                            // apply after loop
                                        }
                                    }
                                    continue;
                                }
                            }
                            let selected = idx == self.active_page;
                            let mut tab_rt = egui::RichText::new(&page.display_name).size(13.0);
                            if selected {
                                tab_rt = tab_rt.strong().color(self.selected_text_color());
                            }
                            let resp = ui.add(
                                egui::Button::new(tab_rt)
                                    .selected(selected)
                                    .min_size(egui::vec2(76.0, 28.0)),
                            );
                            if resp.clicked() {
                                self.active_page = idx;
                                self.selected_visual = None;
                            }
                            if resp.double_clicked() {
                                self.renaming_page = Some((idx, page.display_name.clone()));
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Cambiar nombre").clicked() {
                                    self.renaming_page = Some((idx, page.display_name.clone()));
                                    ui.close_menu();
                                }
                                if ui.button("Duplicar página").clicked() {
                                    duplicate_page = Some(idx);
                                    ui.close_menu();
                                }
                                if page_count > 1 && ui.button("Eliminar página").clicked() {
                                    delete_page = Some(idx);
                                    ui.close_menu();
                                }
                            });
                        }
                        if let Some((r_idx, buf)) = self.renaming_page.take() {
                            let commit = ui.input(|i| i.key_pressed(egui::Key::Enter))
                                || ui.input(|i| i.pointer.any_click());
                            if commit {
                                if let Some(p) = self.doc.pages.get_mut(r_idx) {
                                    if !buf.trim().is_empty() {
                                        p.display_name = buf.trim().to_string();
                                    }
                                }
                            } else {
                                self.renaming_page = Some((r_idx, buf));
                            }
                        }
                        if let Some(idx) = duplicate_page {
                            if let Some(src) = self.doc.pages.get(idx).cloned() {
                                let n = self.doc.pages.len() + 1;
                                let mut copy = src;
                                copy.name = format!("ReportSection{n}");
                                copy.display_name = format!("{} (copia)", copy.display_name);
                                self.doc.pages.insert(idx + 1, copy);
                                self.active_page = idx + 1;
                                self.selected_visual = None;
                            }
                        }
                        if let Some(idx) = delete_page {
                            self.doc.pages.remove(idx);
                            if self.active_page >= self.doc.pages.len() {
                                self.active_page = self.doc.pages.len().saturating_sub(1);
                            }
                            self.selected_visual = None;
                        }
                        if ui
                            .button("➕ Nueva página")
                            .on_hover_text("Agregar nueva página")
                            .clicked()
                        {
                            let n = self.doc.pages.len() + 1;
                            self.doc.pages.push(ReportPage {
                                name: format!("ReportSection{n}"),
                                display_name: format!("Página {n}"),
                                width: 1280.0,
                                height: 720.0,
                                visuals: Vec::new(),
                            });
                            self.active_page = self.doc.pages.len() - 1;
                            self.selected_visual = None;
                        }
                        if !self.active_filters.is_empty() {
                            ui.separator();
                            if ui.button("🧹 Limpiar filtros").clicked() {
                                self.active_filters.clear();
                            }
                        }
                    });
                });
        }

        // Main Center Area
        egui::CentralPanel::default().show(ctx, |ui| match self.view_mode {
            ViewMode::Report => self.render_report_canvas(ui),
            ViewMode::Data => self.render_data_view(ui),
            ViewMode::Model => self.render_model_view(ui, ctx),
        });

        // Modal import dialog (if active)
        if let Some(dlg) = &mut self.import_dialog {
            if let Some(result) = dlg.show(ctx) {
                self.import_dialog = None;
                if let Some(res) = result {
                    self.add_queries(res.queries, res.open_editor);
                }
            }
        }

        // Modal DAX editor (if active)
        self.show_dax_modal(ctx);

        // Modal Combine / Merge / Append (if active)
        self.show_combine_modal(ctx);

        // Modal Settings (if active)
        self.show_settings_modal(ctx);
    }
}

impl PowerDataApp {
    fn selected_text_color(&self) -> egui::Color32 {
        match (self.settings.theme, self.settings.high_contrast) {
            (ThemeMode::Dark, _) => egui::Color32::BLACK,
            (ThemeMode::Light, _) => egui::Color32::WHITE,
        }
    }

    fn brand_color(&self) -> egui::Color32 {
        match (self.settings.theme, self.settings.high_contrast) {
            (ThemeMode::Dark, true) => egui::Color32::from_rgb(255, 230, 0),
            (ThemeMode::Dark, false) => egui::Color32::from_rgb(250, 204, 21),
            (ThemeMode::Light, true) => egui::Color32::from_rgb(0, 0, 0),
            (ThemeMode::Light, false) => egui::Color32::from_rgb(146, 98, 0),
        }
    }

    fn handle_keyboard_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.dax_modal.is_some() {
                self.dax_modal = None;
                return;
            }
            if self.combine_modal.is_some() {
                self.combine_modal = None;
                return;
            }
            if self.show_settings_modal {
                self.show_settings_modal = false;
                return;
            }
            if self.selected_visual.is_some() {
                self.selected_visual = None;
            }
        }

        if ctx.wants_keyboard_input() {
            return;
        }

        let (ctrl, k1, k2, k3, ks, ko, kplus, kminus, k0, kdel) = ctx.input(|i| {
            (
                i.modifiers.ctrl || i.modifiers.command,
                i.key_pressed(egui::Key::Num1),
                i.key_pressed(egui::Key::Num2),
                i.key_pressed(egui::Key::Num3),
                i.key_pressed(egui::Key::S),
                i.key_pressed(egui::Key::O),
                i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals),
                i.key_pressed(egui::Key::Minus),
                i.key_pressed(egui::Key::Num0),
                i.key_pressed(egui::Key::Delete),
            )
        });

        if ctrl && k1 && !self.show_start_screen {
            self.view_mode = ViewMode::Report;
        } else if ctrl && k2 && !self.show_start_screen {
            self.view_mode = ViewMode::Data;
        } else if ctrl && k3 && !self.show_start_screen {
            self.view_mode = ViewMode::Model;
        } else if ctrl && ks && !self.show_start_screen {
            self.save_project_dialog();
        } else if ctrl && ko {
            self.open_project_dialog();
        } else if ctrl && kplus {
            self.settings.ui_scale = (self.settings.ui_scale + 0.25).min(2.0);
            self.settings.save();
        } else if ctrl && kminus {
            self.settings.ui_scale = (self.settings.ui_scale - 0.25).max(1.0);
            self.settings.save();
        } else if ctrl && k0 {
            self.settings.ui_scale = 1.0;
            self.settings.save();
        } else if kdel && !self.show_start_screen && self.view_mode == ViewMode::Report {
            if let Some(id) = self.selected_visual.take() {
                if let Some(page) = self.doc.pages.get_mut(self.active_page) {
                    page.visuals.retain(|v| v.id != id);
                }
            }
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        let key = (
            self.settings.theme,
            self.settings.high_contrast,
            (self.settings.ui_scale * 100.0).round() as i32,
        );
        if self.theme_applied == Some(key) {
            return;
        }
        let mut visuals = match self.settings.theme {
            ThemeMode::Dark => egui::Visuals::dark(),
            ThemeMode::Light => egui::Visuals::light(),
        };
        visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(5);
        visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(5);
        visuals.widgets.active.corner_radius = egui::CornerRadius::same(5);
        visuals.window_corner_radius = egui::CornerRadius::same(8);

        let (sel_bg, sel_fg, hover_border) = match (self.settings.theme, self.settings.high_contrast) {
            (ThemeMode::Dark, true) => (
                egui::Color32::from_rgb(255, 230, 0),
                egui::Color32::BLACK,
                egui::Color32::from_rgb(255, 230, 0),
            ),
            (ThemeMode::Dark, false) => (
                egui::Color32::from_rgb(235, 185, 25),
                egui::Color32::BLACK,
                egui::Color32::from_rgb(242, 200, 17),
            ),
            (ThemeMode::Light, true) => (
                egui::Color32::from_rgb(0, 75, 170),
                egui::Color32::WHITE,
                egui::Color32::from_rgb(0, 75, 170),
            ),
            (ThemeMode::Light, false) => (
                egui::Color32::from_rgb(20, 105, 195),
                egui::Color32::WHITE,
                egui::Color32::from_rgb(20, 105, 195),
            ),
        };
        visuals.selection.bg_fill = sel_bg;
        visuals.selection.stroke = egui::Stroke::new(1.5_f32, sel_fg);
        visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.5_f32, hover_border);

        if self.settings.high_contrast {
            if self.settings.theme == ThemeMode::Dark {
                visuals.panel_fill = egui::Color32::BLACK;
                visuals.window_fill = egui::Color32::from_rgb(12, 12, 12);
                visuals.override_text_color = Some(egui::Color32::WHITE);
                visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_gray(180));
            } else {
                visuals.panel_fill = egui::Color32::WHITE;
                visuals.window_fill = egui::Color32::WHITE;
                visuals.override_text_color = Some(egui::Color32::BLACK);
                visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, egui::Color32::BLACK);
            }
        }

        ctx.set_visuals(visuals);
        ctx.set_pixels_per_point(self.settings.ui_scale);

        let mut style = (*ctx.style()).clone();
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        ctx.set_style(style);

        self.theme_applied = Some(key);
    }

    fn render_start_screen(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("start_top")
            .exact_height(46.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(12.0);
                    ui.colored_label(
                        self.brand_color(),
                        egui::RichText::new("PowerData").strong().size(20.0),
                    );
                    ui.weak("— BI de código abierto para Linux y escritorio");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(12.0);
                        if ui.button("⚙ Configuración").clicked() {
                            self.show_settings_modal = true;
                        }
                        let theme_lbl = match self.settings.theme {
                            ThemeMode::Dark => "☀ Modo claro",
                            ThemeMode::Light => "🌙 Modo oscuro",
                        };
                        if ui.button(theme_lbl).clicked() {
                            self.settings.theme = match self.settings.theme {
                                ThemeMode::Dark => ThemeMode::Light,
                                ThemeMode::Light => ThemeMode::Dark,
                            };
                            self.settings.save();
                        }
                    });
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(28.0);
            ui.vertical_centered(|ui| {
                egui::Frame::group(ui.style())
                    .inner_margin(egui::Margin::same(24))
                    .corner_radius(10.0)
                    .show(ui, |ui| {
                        ui.set_max_width(860.0);
                        ui.columns(2, |cols| {
                            // Left column: Start actions
                            cols[0].heading("Comenzar");
                            cols[0].add_space(10.0);

                            let btn_size = egui::vec2(340.0, 38.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("📄  Nuevo proyecto en blanco"))
                                .clicked()
                            {
                                self.new_blank_project();
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("💼  Abrir proyecto (.pdata)..."))
                                .clicked()
                            {
                                self.open_project_dialog();
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("📂  Abrir archivo .pbix / .pbit..."))
                                .clicked()
                            {
                                self.open_pbix_dialog();
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("📄  Importar CSV / Texto..."))
                                .clicked()
                            {
                                self.open_csv_dialog();
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("📊  Importar libro de Excel..."))
                                .clicked()
                            {
                                self.open_excel_dialog();
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("🧾  Importar archivo JSON..."))
                                .clicked()
                            {
                                self.open_json_dialog();
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("📝  Especificar datos manualmente..."))
                                .clicked()
                            {
                                self.new_blank_project();
                                self.import_dialog = Some(ImportDialog::open_manual());
                            }
                            cols[0].add_space(12.0);
                            cols[0].separator();
                            cols[0].add_space(8.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("➡  Continuar donde lo dejé"))
                                .clicked()
                            {
                                self.show_start_screen = false;
                            }

                            // Right column: Recent projects
                            cols[1].horizontal(|ui| {
                                ui.heading("Proyectos recientes");
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if !self.settings.recent_files.is_empty()
                                        && ui.small_button("Limpiar").clicked()
                                    {
                                        self.settings.recent_files.clear();
                                        self.settings.save();
                                    }
                                });
                            });
                            cols[1].add_space(10.0);

                            if self.settings.recent_files.is_empty() {
                                cols[1].weak("Aún no hay archivos recientes.\nAbre un .pbix, CSV o Excel para verlo aquí.");
                            } else {
                                let recents = self.settings.recent_files.clone();
                                let mut open_item: Option<RecentItem> = None;
                                egui::ScrollArea::vertical()
                                    .max_height(320.0)
                                    .show(&mut cols[1], |ui| {
                                        for item in recents {
                                            let name = item
                                                .path
                                                .file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or("Archivo");
                                            let full = item.path.to_string_lossy();
                                            let resp = ui
                                                .add_sized(
                                                    egui::vec2(ui.available_width(), 38.0),
                                                    egui::Button::new(format!("{}  {}", item.kind.icon(), name)),
                                                )
                                                .on_hover_text(full.as_ref());
                                            if resp.clicked() {
                                                open_item = Some(item);
                                            }
                                        }
                                    });
                                if let Some(item) = open_item {
                                    match item.kind {
                                        RecentKind::Pbix => self.load_pbix_path(&item.path),
                                        RecentKind::Csv => self.open_csv_path(item.path),
                                        RecentKind::Excel => self.open_excel_path(item.path),
                                        RecentKind::Json => self.open_json_path(item.path),
                                        RecentKind::Project => self.load_project_path(&item.path),
                                    }
                                }
                            }
                        });
                    });
            });
        });
    }

    fn show_settings_modal(&mut self, ctx: &egui::Context) {
        if !self.show_settings_modal {
            return;
        }
        let mut open = true;
        egui::Window::new("⚙ Configuración de PowerData")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                ui.label(egui::RichText::new("Apariencia").strong());
                ui.add_space(4.0);
                let prev_theme = self.settings.theme;
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.settings.theme, ThemeMode::Dark, "🌙 Modo oscuro");
                    ui.radio_value(&mut self.settings.theme, ThemeMode::Light, "☀ Modo claro");
                });
                if self.settings.theme != prev_theme {
                    self.settings.save();
                }
                if ui
                    .checkbox(
                        &mut self.settings.high_contrast,
                        "Alto contraste (WCAG AA/AAA)",
                    )
                    .changed()
                {
                    self.settings.save();
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Zoom (escala):");
                    for pct in [100, 125, 150, 175, 200] {
                        let scale = pct as f32 / 100.0;
                        let sel = (self.settings.ui_scale - scale).abs() < 0.05;
                        if ui.selectable_label(sel, format!("{pct}%")).clicked() {
                            self.settings.ui_scale = scale;
                            self.settings.save();
                        }
                    }
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                egui::CollapsingHeader::new("⌨ Atajos de teclado")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.label("Ctrl+1 / 2 / 3 — Cambiar entre Informe, Datos y Modelo");
                        ui.label("Ctrl+S — Guardar proyecto (.pdata)");
                        ui.label("Ctrl+O — Abrir proyecto (.pdata)");
                        ui.label("Ctrl++ / Ctrl+- / Ctrl+0 — Zoom de interfaz");
                        ui.label("Esc — Cerrar ventanas o deseleccionar");
                        ui.label("Supr — Eliminar visual seleccionado");
                    });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Inicio").strong());
                if ui
                    .checkbox(
                        &mut self.settings.show_start_on_launch,
                        "Mostrar menú inicial al abrir la aplicación",
                    )
                    .changed()
                {
                    self.settings.save();
                }

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "Proyectos recientes guardados: {}",
                        self.settings.recent_files.len()
                    ));
                    if ui
                        .add_enabled(
                            !self.settings.recent_files.is_empty(),
                            egui::Button::new("Limpiar"),
                        )
                        .clicked()
                    {
                        self.settings.recent_files.clear();
                        self.settings.save();
                    }
                });
            });
        if !open {
            self.show_settings_modal = false;
        }
    }

    fn show_combine_modal(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.combine_modal.take() else {
            return;
        };
        let mut keep_open = true;
        let table_names: Vec<String> = self.loaded_tables.iter().map(|t| t.name.clone()).collect();
        let table_cols: std::collections::HashMap<String, Vec<String>> = self
            .loaded_tables
            .iter()
            .map(|t| (t.name.clone(), t.column_names()))
            .collect();
        let cols_of = |tname: &str| -> Vec<String> {
            table_cols.get(tname).cloned().unwrap_or_default()
        };

        egui::Window::new("🔗 Combinar o Anexar consultas")
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut modal.mode, CombineMode::Merge, "🔗 Combinar (JOIN)");
                    ui.radio_value(&mut modal.mode, CombineMode::Append, "📚 Anexar (UNION)");
                });
                ui.separator();

                ui.horizontal(|ui| {
                    ui.label("Tabla 1:");
                    egui::ComboBox::from_id_salt("comb_t1")
                        .selected_text(&modal.left_table)
                        .show_ui(ui, |ui| {
                            for n in &table_names {
                                if ui.selectable_value(&mut modal.left_table, n.clone(), n).changed() {
                                    modal.left_col = cols_of(n).first().cloned().unwrap_or_default();
                                }
                            }
                        });
                    if modal.mode == CombineMode::Merge {
                        ui.label("Columna:");
                        egui::ComboBox::from_id_salt("comb_c1")
                            .selected_text(&modal.left_col)
                            .show_ui(ui, |ui| {
                                for c in cols_of(&modal.left_table) {
                                    ui.selectable_value(&mut modal.left_col, c.clone(), c);
                                }
                            });
                    }
                });

                ui.horizontal(|ui| {
                    ui.label("Tabla 2:");
                    egui::ComboBox::from_id_salt("comb_t2")
                        .selected_text(&modal.right_table)
                        .show_ui(ui, |ui| {
                            for n in &table_names {
                                if ui.selectable_value(&mut modal.right_table, n.clone(), n).changed() {
                                    modal.right_col = cols_of(n).first().cloned().unwrap_or_default();
                                }
                            }
                        });
                    if modal.mode == CombineMode::Merge {
                        ui.label("Columna:");
                        egui::ComboBox::from_id_salt("comb_c2")
                            .selected_text(&modal.right_col)
                            .show_ui(ui, |ui| {
                                for c in cols_of(&modal.right_table) {
                                    ui.selectable_value(&mut modal.right_col, c.clone(), c);
                                }
                            });
                    }
                });

                if modal.mode == CombineMode::Merge {
                    ui.horizontal(|ui| {
                        ui.label("Tipo de unión:");
                        egui::ComboBox::from_id_salt("comb_join")
                            .selected_text(modal.join_kind.label())
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut modal.join_kind,
                                    JoinKind::LeftOuter,
                                    JoinKind::LeftOuter.label(),
                                );
                                ui.selectable_value(
                                    &mut modal.join_kind,
                                    JoinKind::Inner,
                                    JoinKind::Inner.label(),
                                );
                            });
                    });
                }

                ui.horizontal(|ui| {
                    ui.label("Nombre resultado:");
                    ui.text_edit_singleline(&mut modal.new_name);
                });

                if let Some(err) = &modal.error {
                    ui.colored_label(err_color(ui), err);
                }

                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("✔ Crear tabla").clicked() {
                        let name = if modal.new_name.trim().is_empty() {
                            "TablaCombinada".to_string()
                        } else {
                            modal.new_name.trim().to_string()
                        };
                        let t1 = self.loaded_tables.iter().find(|t| t.name == modal.left_table);
                        let t2 = self.loaded_tables.iter().find(|t| t.name == modal.right_table);
                        match (t1, t2) {
                            (Some(l), Some(r)) => {
                                let res = match modal.mode {
                                    CombineMode::Merge => merge_tables(
                                        l,
                                        r,
                                        &modal.left_col,
                                        &modal.right_col,
                                        modal.join_kind,
                                        &name,
                                    ),
                                    CombineMode::Append => Ok(append_tables(l, r, &name)),
                                };
                                match res {
                                    Ok(new_t) => {
                                        self.dax_tables.push(new_t);
                                        self.apply_queries();
                                        if !self.loaded_tables.is_empty() {
                                            self.active_data_table = self.loaded_tables.len() - 1;
                                            self.view_mode = ViewMode::Data;
                                        }
                                        keep_open = false;
                                    }
                                    Err(e) => modal.error = Some(e),
                                }
                            }
                            _ => modal.error = Some("Selecciona dos tablas válidas".into()),
                        }
                    }
                    if ui.button("Cancelar").clicked() {
                        keep_open = false;
                    }
                });
            });

        if keep_open {
            self.combine_modal = Some(modal);
        }
    }
}

impl PowerDataApp {
    fn add_visual(&mut self, visual_type: &str, default_title: &str) {
        if self.doc.pages.is_empty() {
            self.doc.pages.push(ReportPage {
                name: "ReportSection1".into(),
                display_name: "Página 1".into(),
                width: 1280.0,
                height: 720.0,
                visuals: Vec::new(),
            });
            self.active_page = 0;
        }
        let seq = self.next_visual_seq;
        self.next_visual_seq += 1;
        let id = format!("user_v_{seq}");
        let offset = ((seq % 6) as f32) * 28.0;
        let (w, h) = match visual_type {
            "card" | "gauge" => (260.0, 150.0),
            "slicer" => (320.0, 130.0),
            "multiRowCard" => (380.0, 140.0),
            _ => (460.0, 300.0),
        };
        if let Some(page) = self.doc.pages.get_mut(self.active_page) {
            page.visuals.push(VisualContainer {
                id: id.clone(),
                x: 40.0 + offset,
                y: 40.0 + offset,
                width: w,
                height: h,
                visual_type: visual_type.to_string(),
                title: Some(format!("{default_title} {seq}")),
                fields: Vec::new(),
                bindings: VisualBindings::default(),
                format: VisualFormat::default(),
            });
            self.selected_visual = Some(id);
            self.view_mode = ViewMode::Report;
        }
    }

    fn render_data_inspector(&mut self, ui: &mut egui::Ui) {
        let btn_size = egui::vec2(ui.available_width(), 34.0);
        if let Some(table) = self.loaded_tables.get(self.active_data_table).cloned() {
            ui.label(egui::RichText::new(format!("🗂 {}", table.name)).strong().size(15.0));
            ui.weak(format!(
                "{} columnas · {} filas",
                table.column_count(),
                table.row_count()
            ));
            ui.add_space(8.0);

            let first_col = table
                .columns
                .first()
                .map(|c| c.name.clone())
                .unwrap_or_else(|| "Columna".into());

            if ui
                .add_sized(btn_size, egui::Button::new("➕ Nueva columna (DAX)"))
                .clicked()
            {
                self.dax_modal = Some(DaxModal {
                    kind: DaxKind::Column,
                    target_table: table.name.clone(),
                    formula: format!(
                        "NuevaColumna = IF({}[{first_col}] <> BLANK(), \"OK\", \"Vacío\")",
                        table.name
                    ),
                    error: None,
                });
            }
            ui.add_space(4.0);
            if ui
                .add_sized(btn_size, egui::Button::new("📐 Nueva medida (DAX)"))
                .clicked()
            {
                self.dax_modal = Some(DaxModal {
                    kind: DaxKind::Measure,
                    target_table: table.name.clone(),
                    formula: format!("Total {first_col} = SUM({}[{first_col}])", table.name),
                    error: None,
                });
            }
            ui.add_space(4.0);
            if ui
                .add_sized(btn_size, egui::Button::new("📊 Nueva tabla (DAX)"))
                .clicked()
            {
                self.dax_modal = Some(DaxModal {
                    kind: DaxKind::Table,
                    target_table: table.name.clone(),
                    formula: format!(
                        "Resumen_{} = SUMMARIZE({}, {}[{first_col}], \"Conteo\", COUNTROWS({}))",
                        table.name, table.name, table.name, table.name
                    ),
                    error: None,
                });
            }

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            if let Some(qi) = self.queries.iter().position(|q| q.name == table.name) {
                if ui
                    .add_sized(btn_size, egui::Button::new("⚙ Transformar en Power Query"))
                    .clicked()
                {
                    self.query_editor = Some(QueryEditor::new(self.queries.clone(), qi));
                }
                ui.add_space(4.0);
            }
            if ui
                .add_sized(btn_size, egui::Button::new("💾 Exportar tabla a CSV"))
                .clicked()
            {
                self.export_table_csv_dialog(self.active_data_table);
            }

            let table_measures: Vec<Measure> = self
                .measures
                .iter()
                .filter(|m| m.table == table.name)
                .cloned()
                .collect();
            if !table_measures.is_empty() {
                ui.add_space(8.0);
                ui.separator();
                ui.label(egui::RichText::new("Medidas DAX de esta tabla:").strong());
                let mut remove_name: Option<String> = None;
                for m in table_measures {
                    ui.horizontal(|ui| {
                        ui.label(format!("📐 {}", m.name));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("🗑").on_hover_text("Eliminar medida").clicked() {
                                remove_name = Some(m.name.clone());
                            }
                        });
                    });
                }
                if let Some(rm) = remove_name {
                    self.measures
                        .retain(|m| !(m.table == table.name && m.name == rm));
                }
            }
        } else {
            ui.weak("Importa un CSV, Excel o JSON para ver las herramientas de tabla.");
            ui.add_space(8.0);
            if ui
                .add_sized(btn_size, egui::Button::new("📄 Importar CSV..."))
                .clicked()
            {
                self.open_csv_dialog();
            }
            ui.add_space(4.0);
            if ui
                .add_sized(btn_size, egui::Button::new("📊 Importar Excel..."))
                .clicked()
            {
                self.open_excel_dialog();
            }
            ui.add_space(4.0);
            if ui
                .add_sized(btn_size, egui::Button::new("🧾 Importar JSON..."))
                .clicked()
            {
                self.open_json_dialog();
            }
        }
    }

    fn render_model_inspector(&mut self, ui: &mut egui::Ui, field_tables: &[DataTable]) {
        let btn_size = egui::vec2(ui.available_width(), 34.0);
        ui.weak(format!(
            "{} tablas · {} relaciones",
            field_tables.len(),
            self.model_state.relationships.len()
        ));
        ui.add_space(6.0);

        if ui
            .add_enabled(
                field_tables.len() >= 2,
                egui::Button::new("🔗 + Nueva relación").min_size(btn_size),
            )
            .clicked()
        {
            let t0 = field_tables[0].name.clone();
            let c0 = field_tables[0].columns.first().cloned().unwrap_or_default();
            let t1 = field_tables[1].name.clone();
            let c1 = field_tables[1].columns.first().cloned().unwrap_or_default();
            self.model_state.new_rel_modal = Some(ui::model_view::NewRelModal {
                from_table: t0,
                from_col: c0,
                to_table: t1,
                to_col: c1,
                cardinality: Cardinality::ManyToOne,
            });
        }
        ui.add_space(4.0);
        if ui
            .add_sized(btn_size, egui::Button::new("🔀 Auto-ordenar diagrama"))
            .clicked()
        {
            self.model_state.positions.clear();
        }
        ui.add_space(4.0);
        if ui
            .add_sized(btn_size, egui::Button::new("📊 Nueva tabla calculada (DAX)"))
            .clicked()
        {
            self.dax_modal = Some(DaxModal {
                kind: DaxKind::Table,
                target_table: String::new(),
                formula: "Calendario = CALENDAR(DATE(2024,1,1), DATE(2024,12,31))".into(),
                error: None,
            });
        }

        ui.add_space(8.0);
        ui.separator();
        ui.label(egui::RichText::new("Relaciones activas:").strong());
        ui.add_space(4.0);

        if self.model_state.relationships.is_empty() {
            ui.weak("No hay relaciones.\nCrea una con 'Nueva relación' o haz clic derecho en una tabla del diagrama.");
        } else {
            let mut remove_idx: Option<usize> = None;
            egui::ScrollArea::vertical()
                .id_salt("rels_inspector_scroll")
                .show(ui, |ui| {
                    for (i, rel) in self.model_state.relationships.iter().enumerate() {
                        ui.group(|ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{}.{} → {}.{}",
                                            rel.from_table, rel.from_col, rel.to_table, rel.to_col
                                        ))
                                        .strong(),
                                    );
                                    ui.weak(rel.cardinality.label());
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .button("🗑")
                                            .on_hover_text("Eliminar relación")
                                            .clicked()
                                        {
                                            remove_idx = Some(i);
                                        }
                                    },
                                );
                            });
                        });
                    }
                });
            if let Some(i) = remove_idx {
                self.model_state.relationships.remove(i);
            }
        }
    }

    fn render_visual_inspector(&mut self, ui: &mut egui::Ui, field_tables: &[DataTable]) {
        let mut delete_id: Option<String> = None;
        let has_selection = self.selected_visual.is_some();
        let numeric_cols: std::collections::HashSet<String> = self
            .loaded_tables
            .iter()
            .flat_map(|t| {
                t.columns
                    .iter()
                    .filter(|c| c.dtype.is_numeric())
                    .map(move |c| format!("{}.{}", t.name, c.name))
            })
            .collect();
        let measure_refs: std::collections::HashSet<String> = self
            .measures
            .iter()
            .map(|m| format!("{}.{}", m.table, m.name))
            .collect();

        egui::ScrollArea::vertical()
            .id_salt("viz_inspector_scroll")
            .show(ui, |ui| {
                if !has_selection {
                    ui.label(egui::RichText::new("Agregar visual al lienzo").strong());
                    ui.add_space(4.0);
                    let tile_w = ((ui.available_width() - 8.0) / 2.0).max(112.0);
                    let tile_size = egui::vec2(tile_w, 34.0);
                    egui::Grid::new("visual_catalog_grid")
                        .num_columns(2)
                        .spacing([6.0, 6.0])
                        .show(ui, |ui| {
                            for (i, item) in VISUAL_CATALOG.iter().enumerate() {
                                let btn = egui::Button::new(egui::RichText::new(item.short_label).size(13.0))
                                    .corner_radius(6.0);
                                if ui
                                    .add_sized(tile_size, btn)
                                    .on_hover_text(item.full_name)
                                    .clicked()
                                {
                                    self.add_visual(item.vtype, item.full_name);
                                }
                                if i % 2 == 1 {
                                    ui.end_row();
                                }
                            }
                        });
                    ui.add_space(8.0);
                    ui.separator();
                    ui.weak("Haz clic en cualquier visual del lienzo para editar sus ejes y formato.");
                    return;
                }

                if let Some(v) = self.doc.pages.get_mut(self.active_page).and_then(|p| {
                    self.selected_visual
                        .as_ref()
                        .and_then(|id| p.visuals.iter_mut().find(|v| &v.id == id))
                }) {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Propiedades del visual").strong().size(14.5));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_sized(
                                    egui::vec2(126.0, 28.0),
                                    egui::Button::new("🗑 Eliminar visual"),
                                )
                                .clicked()
                            {
                                delete_id = Some(v.id.clone());
                            }
                        });
                    });

                    // Change visual type
                    let current_name = VISUAL_CATALOG
                        .iter()
                        .find(|c| c.vtype == v.visual_type)
                        .map(|c| c.short_label)
                        .unwrap_or(&v.visual_type);
                    egui::ComboBox::from_label("Tipo")
                        .selected_text(current_name)
                        .show_ui(ui, |ui| {
                            for item in VISUAL_CATALOG {
                                ui.selectable_value(
                                    &mut v.visual_type,
                                    item.vtype.to_string(),
                                    item.short_label,
                                );
                            }
                        });

                    let mut title_buf = v.title.clone().unwrap_or_default();
                    ui.horizontal(|ui| {
                        ui.label("Título:");
                        if ui.text_edit_singleline(&mut title_buf).changed() {
                            v.title = if title_buf.is_empty() {
                                None
                            } else {
                                Some(title_buf)
                            };
                        }
                    });

                    ui.add_space(6.0);
                    ui.label(egui::RichText::new("Pozos de datos").strong().size(14.0));
                    ui.add_space(2.0);

                    // Eje X / Categoría
                    role_single_picker(
                        ui,
                        "Eje X / Categoría",
                        "x_axis",
                        &mut v.bindings.x_axis,
                        field_tables,
                    );

                    // Eje Y / Valores (with aggregation)
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Eje Y / Valores").strong().size(13.0));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if !field_tables.is_empty() {
                                    ui.menu_button("➕ Agregar", |ui| {
                                        field_picker_menu(ui, field_tables, |qref| {
                                            let default_agg = if numeric_cols.contains(&qref)
                                                || measure_refs.contains(&qref)
                                            {
                                                AggFunc::Sum
                                            } else {
                                                AggFunc::Count
                                            };
                                            v.bindings.y_axis.push((qref, default_agg));
                                        });
                                    });
                                }
                            });
                        });
                        if v.bindings.y_axis.is_empty() {
                            ui.weak("Sin valores asignados");
                        } else {
                            let mut remove_y: Option<usize> = None;
                            for (i, (qref, func)) in v.bindings.y_axis.iter_mut().enumerate() {
                                ui.horizontal(|ui| {
                                    if ui.button("×").on_hover_text("Quitar campo").clicked() {
                                        remove_y = Some(i);
                                    }
                                    let short = qref.split('.').last().unwrap_or(qref.as_str());
                                    ui.label(egui::RichText::new(short).strong().size(12.5))
                                        .on_hover_text(qref.as_str());
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        egui::ComboBox::from_id_salt(("agg", i))
                                            .width(86.0)
                                            .selected_text(func.label())
                                            .show_ui(ui, |ui| {
                                                for a in AggFunc::ALL {
                                                    ui.selectable_value(func, a, a.label());
                                                }
                                            });
                                    });
                                });
                            }
                            if let Some(i) = remove_y {
                                v.bindings.y_axis.remove(i);
                            }
                        }
                    });

                    // Leyenda
                    role_single_picker(
                        ui,
                        "Leyenda",
                        "legend",
                        &mut v.bindings.legend,
                        field_tables,
                    );

                    // Filas (Tabla / Matriz)
                    role_multi_picker(ui, "Filas / Columnas tabla", "rows", &mut v.bindings.rows, field_tables);

                    // Columnas (Matriz / Tabla)
                    role_multi_picker(
                        ui,
                        "Columnas extra",
                        "cols",
                        &mut v.bindings.columns,
                        field_tables,
                    );

                    // Formatting
                    ui.add_space(6.0);
                    egui::CollapsingHeader::new("🎨 Dar formato")
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.checkbox(&mut v.format.show_title, "Mostrar título");
                            ui.checkbox(&mut v.format.show_labels, "Mostrar etiquetas de datos");
                            ui.horizontal(|ui| {
                                ui.label("Color:");
                                for rgb in [
                                    [17, 141, 255],
                                    [230, 108, 55],
                                    [18, 35, 158],
                                    [107, 0, 123],
                                    [22, 163, 74],
                                ] {
                                    let c = egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                                    let (rect, resp) = ui.allocate_exact_size(
                                        egui::vec2(18.0, 18.0),
                                        egui::Sense::click(),
                                    );
                                    ui.painter().rect_filled(rect, 3.0, c);
                                    if resp.clicked() {
                                        v.format.accent_color = rgb;
                                    }
                                }
                            });
                        });

                    ui.add_space(6.0);
                    egui::CollapsingHeader::new("➕ Agregar otro visual")
                        .default_open(false)
                        .show(ui, |ui| {
                            let tile_w = ((ui.available_width() - 8.0) / 2.0).max(105.0);
                            let tile_size = egui::vec2(tile_w, 32.0);
                            egui::Grid::new("visual_catalog_grid_sub")
                                .num_columns(2)
                                .spacing([6.0, 6.0])
                                .show(ui, |ui| {
                                    for (i, item) in VISUAL_CATALOG.iter().enumerate() {
                                        let btn = egui::Button::new(egui::RichText::new(item.short_label).size(12.5))
                                            .corner_radius(6.0);
                                        if ui
                                            .add_sized(tile_size, btn)
                                            .on_hover_text(item.full_name)
                                            .clicked()
                                        {
                                            self.add_visual(item.vtype, item.full_name);
                                        }
                                        if i % 2 == 1 {
                                            ui.end_row();
                                        }
                                    }
                                });
                        });
                }
            });

        if let Some(id) = delete_id {
            if let Some(page) = self.doc.pages.get_mut(self.active_page) {
                page.visuals.retain(|v| v.id != id);
            }
            self.selected_visual = None;
        }
    }

    fn render_report_canvas(&mut self, ui: &mut egui::Ui) {
        let Some(page) = self.doc.pages.get(self.active_page).cloned() else {
            ui.centered_and_justified(|ui| {
                ui.label("Este archivo PBIX no contiene páginas de reporte.");
            });
            return;
        };

        let avail = ui.available_size();
        let pad = 20.0;
        let scale_x = ((avail.x - pad * 2.0) / page.width.max(1.0)).max(0.1);
        let scale_y = ((avail.y - pad * 2.0) / page.height.max(1.0)).max(0.1);
        let scale = scale_x.min(scale_y).min(1.2);

        let canvas_size = egui::vec2(page.width * scale, page.height * scale);
        let (response, painter) = ui.allocate_painter(avail, egui::Sense::click());
        let origin = response.rect.center() - canvas_size * 0.5;
        let page_rect = egui::Rect::from_min_size(origin, canvas_size);

        // Page background
        painter.rect_filled(page_rect, 4.0, egui::Color32::from_rgb(245, 246, 248));
        painter.rect_stroke(
            page_rect,
            4.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(200, 204, 210)),
            egui::StrokeKind::Outside,
        );

        let mut clicked_any = false;
        let mut drag_updates: Vec<(String, egui::Vec2)> = Vec::new();
        let mut resize_updates: Vec<(String, egui::Vec2)> = Vec::new();

        for visual in &page.visuals {
            let v_rect = egui::Rect::from_min_size(
                origin + egui::vec2(visual.x * scale, visual.y * scale),
                egui::vec2(visual.width * scale, visual.height * scale),
            );
            let is_selected = self.selected_visual.as_deref() == Some(&visual.id);

            // 1. Register full-box click/drag FIRST so clicking anywhere on the white area
            //    of ANY visual (including slicers) selects or drags it.
            let v_resp = ui.interact(
                v_rect,
                response.id.with(("vis", &visual.id)),
                egui::Sense::click_and_drag(),
            );
            if v_resp.clicked() || v_resp.drag_started() {
                self.selected_visual = Some(visual.id.clone());
                clicked_any = true;
            }
            if v_resp.dragged() {
                drag_updates.push((visual.id.clone(), v_resp.drag_delta() / scale));
            }

            // 2. Draw visual contents (slicer pills register on top of v_resp so they stay clickable).
            draw_visual(
                ui,
                &painter,
                v_rect,
                visual,
                is_selected,
                scale,
                &self.loaded_tables,
                &self.measures,
                &self.model_state.relationships,
                &mut self.active_filters,
            );

            // 3. Register corner resize handle LAST (topmost!) so dragging the bottom-right
            //    corner ALWAYS resizes cleanly without being stolen by v_resp.
            let h_rect = egui::Rect::from_min_max(
                v_rect.max - egui::vec2(18.0, 18.0),
                v_rect.max + egui::vec2(4.0, 4.0),
            );
            let h_resp = ui.interact(
                h_rect,
                response.id.with(("vis_resize", &visual.id)),
                egui::Sense::click_and_drag(),
            );
            if h_resp.hovered() || h_resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
            }
            if h_resp.clicked() || h_resp.drag_started() {
                self.selected_visual = Some(visual.id.clone());
                clicked_any = true;
            }
            if h_resp.dragged() {
                resize_updates.push((visual.id.clone(), h_resp.drag_delta() / scale));
            }
        }

        if !drag_updates.is_empty() {
            if let Some(p) = self.doc.pages.get_mut(self.active_page) {
                for (id, delta) in drag_updates {
                    if let Some(v) = p.visuals.iter_mut().find(|x| x.id == id) {
                        v.x = (v.x + delta.x).clamp(0.0, (p.width - v.width).max(0.0));
                        v.y = (v.y + delta.y).clamp(0.0, (p.height - v.height).max(0.0));
                    }
                }
            }
        }
        if !resize_updates.is_empty() {
            if let Some(p) = self.doc.pages.get_mut(self.active_page) {
                for (id, delta) in resize_updates {
                    if let Some(v) = p.visuals.iter_mut().find(|x| x.id == id) {
                        v.width = (v.width + delta.x).clamp(120.0, p.width - v.x);
                        v.height = (v.height + delta.y).clamp(70.0, p.height - v.y);
                    }
                }
            }
        }

        if response.clicked() && !clicked_any {
            self.selected_visual = None;
        }
    }

    fn render_data_view(&mut self, ui: &mut egui::Ui) {
        if self.loaded_tables.is_empty() {
            ui.heading("Vista de Datos");
            ui.separator();
            ui.add_space(12.0);
            ui.label("Aún no has cargado tablas de datos (CSV, Excel o manuales).");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("📄 Importar CSV...").clicked() {
                    self.open_csv_dialog();
                }
                if ui.button("📊 Importar Excel...").clicked() {
                    self.open_excel_dialog();
                }
                if ui.button("📝 Especificar datos...").clicked() {
                    self.import_dialog = Some(ImportDialog::open_manual());
                }
            });
            if !self.doc.tables.is_empty() {
                ui.add_space(16.0);
                ui.label(
                    egui::RichText::new("Esquema detectado en el PBIX (solo metadatos):").strong(),
                );
                for table in &self.doc.tables {
                    ui.group(|ui| {
                        ui.label(egui::RichText::new(&table.name).strong());
                        ui.horizontal_wrapped(|ui| {
                            for col in &table.columns {
                                ui.label(format!("[{col}]"));
                            }
                        });
                    });
                }
            }
            return;
        }

        // Table selector tabs
        ui.horizontal(|ui| {
            ui.heading("Datos");
            ui.separator();
            for (i, t) in self.loaded_tables.iter().enumerate() {
                let active = i == self.active_data_table;
                let mut rt = egui::RichText::new(format!("🗂 {}", t.name)).size(13.0);
                if active {
                    rt = rt.strong().color(self.selected_text_color());
                }
                if ui
                    .add(
                        egui::Button::new(rt)
                            .selected(active)
                            .min_size(egui::vec2(88.0, 28.0)),
                    )
                    .clicked()
                {
                    self.active_data_table = i;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("💾 Exportar CSV...").clicked() {
                    self.export_table_csv_dialog(self.active_data_table);
                }
                if ui.button("⚙ Transformar datos").clicked() {
                    self.query_editor = Some(QueryEditor::new(
                        self.queries.clone(),
                        self.active_data_table,
                    ));
                }
                if let Some(t) = self.loaded_tables.get(self.active_data_table) {
                    ui.weak(format!("{} cols · {} filas", t.column_count(), t.row_count()));
                }
            });
        });
        ui.separator();

        if let Some(table) = self.loaded_tables.get(self.active_data_table) {
            render_table_grid(ui, table, None, false);
        }
    }

    fn render_model_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if let Some(action) = render_model_diagram(
            ui,
            ctx,
            &mut self.model_state,
            &self.loaded_tables,
            &self.doc.tables,
            &self.doc.entries,
            &self.doc.warnings,
        ) {
            match action {
                ModelAction::NewMeasure(tname) => {
                    let first_col = self
                        .first_col_of(&tname);
                    self.dax_modal = Some(DaxModal {
                        kind: DaxKind::Measure,
                        target_table: tname.clone(),
                        formula: format!("Total {first_col} = SUM({tname}[{first_col}])"),
                        error: None,
                    });
                }
                ModelAction::NewColumn(tname) => {
                    let first_col = self.first_col_of(&tname);
                    self.dax_modal = Some(DaxModal {
                        kind: DaxKind::Column,
                        target_table: tname.clone(),
                        formula: format!(
                            "NuevaColumna = IF({tname}[{first_col}] <> BLANK(), \"OK\", \"Vacío\")"
                        ),
                        error: None,
                    });
                }
                ModelAction::NewTable(tname) => {
                    let first_col = self.first_col_of(&tname);
                    self.dax_modal = Some(DaxModal {
                        kind: DaxKind::Table,
                        target_table: tname.clone(),
                        formula: format!(
                            "Resumen_{tname} = SUMMARIZE({tname}, {tname}[{first_col}], \"Conteo\", COUNTROWS({tname}))"
                        ),
                        error: None,
                    });
                }
                ModelAction::ViewData(tname) => {
                    if let Some(ti) = self.loaded_tables.iter().position(|t| t.name == tname) {
                        self.active_data_table = ti;
                        self.view_mode = ViewMode::Data;
                    }
                }
                ModelAction::EditQuery(tname) => {
                    if let Some(qi) = self.queries.iter().position(|q| q.name == tname) {
                        self.query_editor = Some(QueryEditor::new(self.queries.clone(), qi));
                    } else {
                        self.status_error = Some(format!(
                            "'{tname}' es una tabla calculada DAX (no una consulta Power Query)."
                        ));
                    }
                }
                ModelAction::RefreshQuery(tname) => {
                    if let Some(qi) = self.queries.iter().position(|q| q.name == tname) {
                        if let Some(q) = self.queries.get_mut(qi) {
                            let _ = q.refresh();
                        }
                        self.apply_queries();
                    }
                }
                ModelAction::ExportCsv(tname) => {
                    if let Some(ti) = self.loaded_tables.iter().position(|t| t.name == tname) {
                        self.export_table_csv_dialog(ti);
                    }
                }
                ModelAction::DeleteTable(tname) => {
                    self.queries.retain(|q| q.name != tname);
                    self.dax_tables.retain(|t| t.name != tname);
                    self.measures.retain(|m| m.table != tname);
                    self.apply_queries();
                }
            }
        }
    }

    fn first_col_of(&self, table_name: &str) -> String {
        self.loaded_tables
            .iter()
            .find(|t| t.name == table_name)
            .and_then(|t| t.columns.first().map(|c| c.name.clone()))
            .or_else(|| {
                self.doc
                    .tables
                    .iter()
                    .find(|t| t.name == table_name)
                    .and_then(|t| t.columns.first().cloned())
            })
            .unwrap_or_else(|| "Columna".into())
    }

    fn show_dax_modal(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.dax_modal.take() else {
            return;
        };
        let mut keep_open = true;
        let title = match modal.kind {
            DaxKind::Measure => format!("Nueva medida DAX — {}", modal.target_table),
            DaxKind::Column => format!("Nueva columna calculada DAX — {}", modal.target_table),
            DaxKind::Table => "Nueva tabla calculada DAX".to_string(),
        };

        egui::Window::new(title)
            .collapsible(false)
            .resizable(true)
            .default_size([560.0, 320.0])
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                ui.label("Fórmula DAX (Nombre = Expresión):");
                ui.add(
                    egui::TextEdit::multiline(&mut modal.formula)
                        .code_editor()
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                );
                if let Some(err) = &modal.error {
                    ui.colored_label(err_color(ui), err);
                }
                ui.add_space(4.0);
                ui.label(egui::RichText::new("Funciones DAX:").small().strong());
                ui.horizontal_wrapped(|ui| {
                    for hint in dax_function_hints() {
                        if ui.small_button(*hint).clicked() {
                            modal.formula.push_str(hint);
                        }
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("✔ Aplicar").clicked() {
                        match modal.kind {
                            DaxKind::Measure => match split_assignment(&modal.formula) {
                                Ok((name, expr_src)) => match parse_dax(&expr_src) {
                                    Ok(_) => {
                                        self.measures.push(Measure {
                                            table: modal.target_table.clone(),
                                            name,
                                            expression: expr_src,
                                        });
                                        keep_open = false;
                                    }
                                    Err(e) => modal.error = Some(e),
                                },
                                Err(e) => modal.error = Some(e),
                            },
                            DaxKind::Column => {
                                let snapshot = self.loaded_tables.clone();
                                if let Some(t) = self
                                    .loaded_tables
                                    .iter_mut()
                                    .find(|t| t.name == modal.target_table)
                                {
                                    match add_calculated_column(
                                        t,
                                        &snapshot,
                                        &self.measures,
                                        &self.model_state.relationships,
                                        &modal.formula,
                                    ) {
                                        Ok(_) => {
                                            keep_open = false;
                                        }
                                        Err(e) => modal.error = Some(e),
                                    }
                                } else {
                                    modal.error = Some(
                                        "Esta tabla no tiene datos cargados en memoria (importa un CSV o Excel primero).".into(),
                                    );
                                }
                            }
                            DaxKind::Table => {
                                match eval_calculated_table(
                                    &self.loaded_tables,
                                    &self.measures,
                                    &self.model_state.relationships,
                                    &modal.formula,
                                ) {
                                    Ok(new_table) => {
                                        self.dax_tables.push(new_table);
                                        self.apply_queries();
                                        if !self.loaded_tables.is_empty() {
                                            self.active_data_table = self.loaded_tables.len() - 1;
                                            self.view_mode = ViewMode::Data;
                                        }
                                        keep_open = false;
                                    }
                                    Err(e) => modal.error = Some(e),
                                }
                            }
                        }
                    }
                    if ui.button("Cancelar").clicked() {
                        keep_open = false;
                    }
                });
            });

        if keep_open {
            self.dax_modal = Some(modal);
        }
    }
}

fn field_tables_first(loaded: &[Table], doc_tables: &[DataTable]) -> String {
    loaded
        .first()
        .map(|t| t.name.clone())
        .or_else(|| doc_tables.first().map(|t| t.name.clone()))
        .unwrap_or_else(|| "Tabla".to_string())
}

fn field_picker_menu(
    ui: &mut egui::Ui,
    field_tables: &[DataTable],
    mut on_pick: impl FnMut(String),
) {
    egui::ScrollArea::vertical()
        .max_height(220.0)
        .show(ui, |ui| {
            for t in field_tables {
                for c in &t.columns {
                    let qref = format!("{}.{}", t.name, c);
                    if ui.button(&qref).clicked() {
                        on_pick(qref);
                        ui.close_menu();
                    }
                }
            }
        });
}

fn role_single_picker(
    ui: &mut egui::Ui,
    label: &str,
    _id_salt: &str,
    slot: &mut Option<String>,
    field_tables: &[DataTable],
) {
    ui.group(|ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(label).strong().size(13.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !field_tables.is_empty() {
                    ui.menu_button("➕ Asignar", |ui| {
                        field_picker_menu(ui, field_tables, |qref| *slot = Some(qref));
                    });
                }
            });
        });
        if let Some(current) = slot.clone() {
            ui.horizontal(|ui| {
                if ui.button("×").on_hover_text("Quitar campo").clicked() {
                    *slot = None;
                }
                let short = current.split('.').last().unwrap_or(current.as_str());
                ui.label(egui::RichText::new(short).strong().size(12.5))
                    .on_hover_text(&current);
            });
        } else {
            ui.weak("Sin campo asignado");
        }
    });
}

fn role_multi_picker(
    ui: &mut egui::Ui,
    label: &str,
    _id_salt: &str,
    slots: &mut Vec<String>,
    field_tables: &[DataTable],
) {
    ui.group(|ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(label).strong().size(13.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !field_tables.is_empty() {
                    ui.menu_button("➕ Agregar", |ui| {
                        field_picker_menu(ui, field_tables, |qref| {
                            if !slots.contains(&qref) {
                                slots.push(qref);
                            }
                        });
                    });
                }
            });
        });
        if slots.is_empty() {
            ui.weak("Sin campos agregados");
        } else {
            let mut remove_idx: Option<usize> = None;
            for (i, item) in slots.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.button("×").on_hover_text("Quitar campo").clicked() {
                        remove_idx = Some(i);
                    }
                    let short = item.split('.').last().unwrap_or(item.as_str());
                    ui.label(egui::RichText::new(short).strong().size(12.5))
                        .on_hover_text(item);
                });
            }
            if let Some(i) = remove_idx {
                slots.remove(i);
            }
        }
    });
}

fn err_color(ui: &egui::Ui) -> egui::Color32 {
    if ui.visuals().dark_mode {
        egui::Color32::LIGHT_RED
    } else {
        egui::Color32::from_rgb(185, 28, 28)
    }
}

fn agg_to_str(a: AggFunc) -> &'static str {
    match a {
        AggFunc::Sum => "sum",
        AggFunc::Average => "avg",
        AggFunc::Count => "count",
        AggFunc::Min => "min",
        AggFunc::Max => "max",
    }
}

fn str_to_agg(s: &str) -> AggFunc {
    match s {
        "avg" => AggFunc::Average,
        "count" => AggFunc::Count,
        "min" => AggFunc::Min,
        "max" => AggFunc::Max,
        _ => AggFunc::Sum,
    }
}

fn dtype_to_str(d: DataType) -> &'static str {
    match d {
        DataType::Any => "any",
        DataType::Text => "text",
        DataType::Integer => "int",
        DataType::Decimal => "dec",
        DataType::Boolean => "bool",
        DataType::Date => "date",
        DataType::DateTime => "dt",
    }
}

fn str_to_dtype(s: &str) -> DataType {
    match s {
        "any" => DataType::Any,
        "int" => DataType::Integer,
        "dec" => DataType::Decimal,
        "bool" => DataType::Boolean,
        "date" => DataType::Date,
        "dt" => DataType::DateTime,
        _ => DataType::Text,
    }
}

fn encode_value_json(v: &Value) -> serde_json::Value {
    match v {
        Value::Null => serde_json::Value::Null,
        Value::Int(i) => serde_json::json!({ "t": "i", "v": i }),
        Value::Float(f) => serde_json::json!({ "t": "f", "v": f }),
        Value::Bool(b) => serde_json::json!({ "t": "b", "v": b }),
        Value::Text(s) => serde_json::json!({ "t": "s", "v": s.as_ref() }),
        Value::Date(d) => serde_json::json!({ "t": "d", "v": d.format("%Y-%m-%d").to_string() }),
        Value::DateTime(dt) => {
            serde_json::json!({ "t": "dt", "v": dt.format("%Y-%m-%d %H:%M:%S").to_string() })
        }
        Value::Error(e) => serde_json::json!({ "t": "e", "v": e.as_ref() }),
    }
}

fn decode_value_json(v: &serde_json::Value) -> Value {
    if v.is_null() {
        return Value::Null;
    }
    let Some(t) = v.get("t").and_then(|x| x.as_str()) else {
        return Value::Null;
    };
    let val = v.get("v");
    match t {
        "i" => val.and_then(|x| x.as_i64()).map_or(Value::Null, Value::Int),
        "f" => val.and_then(|x| x.as_f64()).map_or(Value::Null, Value::Float),
        "b" => val.and_then(|x| x.as_bool()).map_or(Value::Null, Value::Bool),
        "s" => val.and_then(|x| x.as_str()).map_or(Value::Null, Value::text),
        "d" => val
            .and_then(|x| x.as_str())
            .and_then(parse_date)
            .map_or(Value::Null, Value::Date),
        "dt" => val
            .and_then(|x| x.as_str())
            .and_then(parse_datetime)
            .map_or(Value::Null, Value::DateTime),
        "e" => val.and_then(|x| x.as_str()).map_or(Value::Null, Value::error),
        _ => Value::Null,
    }
}

fn str_array(v: Option<&serde_json::Value>) -> Vec<String> {
    v.and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|s| s.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}
