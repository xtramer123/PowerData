mod data;
mod pbix;
mod ui;

use data::dax::{
    add_calculated_column, dax_function_hints, eval_calculated_table, eval_dax_query, parse_dax,
    split_assignment, Measure, DAX_REFERENCE,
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
use ui::import_dialog::{ImportDialog, ImportResult};
use ui::model_view::{render_model_diagram, ModelAction, ModelDiagramState};
use ui::query_editor::QueryEditor;
use ui::table_grid::render_table_grid;
use ui::visual_renderer::{
    draw_visual, format_visual_num_with, ActiveFilters, VisualNumberFormat, VISUAL_CATALOG,
};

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
            RecentKind::Pbix => "[PBIX]",
            RecentKind::Csv => "[CSV]",
            RecentKind::Excel => "[XLS]",
            RecentKind::Json => "[JSON]",
            RecentKind::Project => "[PRJ]",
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
    visual_decimals: u8,
    visual_show_all_decimals: bool,
    recent_files: Vec<RecentItem>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            high_contrast: false,
            ui_scale: 1.0,
            show_start_on_launch: true,
            visual_decimals: 2,
            visual_show_all_decimals: false,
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
        let visual_decimals = val
            .get("visual_decimals")
            .and_then(|v| v.as_u64())
            .map(|n| n.min(10) as u8)
            .unwrap_or(2);
        let visual_show_all_decimals = val
            .get("visual_show_all_decimals")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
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
            visual_decimals,
            visual_show_all_decimals,
            recent_files,
        }
    }

    fn visual_number_format(&self) -> VisualNumberFormat {
        VisualNumberFormat {
            decimals: self.visual_decimals.min(10),
            show_all: self.visual_show_all_decimals,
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
            "visual_decimals": self.visual_decimals.min(10),
            "visual_show_all_decimals": self.visual_show_all_decimals,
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
    Dax,
}

#[derive(Clone, Copy)]
enum DaxKind {
    Measure,
    Column,
    Table,
}

struct SavedDaxQuery {
    name: String,
    query: String,
}

struct DaxModal {
    kind: DaxKind,
    target_table: String,
    formula: String,
    error: Option<String>,
    editing_index: Option<usize>,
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

enum PendingDiscardAction {
    CloseApp,
    NewBlank,
    OpenProjectDialog,
    OpenPbixDialog,
    OpenRecentPbix(std::path::PathBuf),
    OpenRecentProject(std::path::PathBuf),
    NewDatabaseFromStart,
    NewManualFromStart,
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
    fields_filter: String,
    dax_query_text: String,
    dax_query_name: String,
    saved_dax_queries: Vec<SavedDaxQuery>,
    active_dax_query_idx: Option<usize>,
    dax_table_formulas: std::collections::HashMap<String, String>,
    dax_query_result: Option<Result<Table, String>>,
    show_dax_reference: bool,
    saved_fingerprint: u64,
    pending_discard: Option<PendingDiscardAction>,
    allow_close: bool,
    last_window_title: String,
}

impl PowerDataApp {
    fn new() -> Self {
        let settings = AppSettings::load();
        let show_start_screen = settings.show_start_on_launch;
        let mut app = Self {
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
            fields_filter: String::new(),
            dax_query_text: "// Escribe una consulta DAX (Ctrl+Enter para ejecutar)\nEVALUATE\nCALENDARAUTO()".into(),
            dax_query_name: "Consulta 1".into(),
            saved_dax_queries: Vec::new(),
            active_dax_query_idx: None,
            dax_table_formulas: std::collections::HashMap::new(),
            dax_query_result: None,
            show_dax_reference: true,
            saved_fingerprint: 0,
            pending_discard: None,
            allow_close: false,
            last_window_title: String::new(),
        };
        app.mark_clean();
        app
    }

    fn project_fingerprint(&self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut h = DefaultHasher::new();

        self.doc.pages.len().hash(&mut h);
        for p in &self.doc.pages {
            p.name.hash(&mut h);
            p.display_name.hash(&mut h);
            p.width.to_bits().hash(&mut h);
            p.height.to_bits().hash(&mut h);
            p.visuals.len().hash(&mut h);
            for v in &p.visuals {
                v.id.hash(&mut h);
                v.visual_type.hash(&mut h);
                v.title.hash(&mut h);
                v.x.to_bits().hash(&mut h);
                v.y.to_bits().hash(&mut h);
                v.width.to_bits().hash(&mut h);
                v.height.to_bits().hash(&mut h);
                v.bindings.x_axis.hash(&mut h);
                v.bindings.y_axis.len().hash(&mut h);
                for (f, a) in &v.bindings.y_axis {
                    f.hash(&mut h);
                    agg_to_str(*a).hash(&mut h);
                }
                v.bindings.legend.hash(&mut h);
                v.bindings.rows.hash(&mut h);
                v.bindings.columns.hash(&mut h);
                v.format.show_title.hash(&mut h);
                v.format.show_labels.hash(&mut h);
                v.format.accent_color.hash(&mut h);
            }
        }

        self.queries.len().hash(&mut h);
        for q in &self.queries {
            q.name.hash(&mut h);
            q.steps.len().hash(&mut h);
            for s in &q.steps {
                format!("{s:?}").hash(&mut h);
            }
        }

        self.loaded_tables.len().hash(&mut h);
        for t in &self.loaded_tables {
            t.name.hash(&mut h);
            t.row_count().hash(&mut h);
            t.columns.len().hash(&mut h);
            for c in &t.columns {
                c.name.hash(&mut h);
                dtype_to_str(c.dtype).hash(&mut h);
                c.values.first().map(Value::display).hash(&mut h);
                c.values.last().map(Value::display).hash(&mut h);
            }
        }

        self.measures.len().hash(&mut h);
        for m in &self.measures {
            m.table.hash(&mut h);
            m.name.hash(&mut h);
            m.expression.hash(&mut h);
        }

        self.model_state.relationships.len().hash(&mut h);
        for r in &self.model_state.relationships {
            r.from_table.hash(&mut h);
            r.from_col.hash(&mut h);
            r.to_table.hash(&mut h);
            r.to_col.hash(&mut h);
            r.cardinality.label().hash(&mut h);
        }

        self.saved_dax_queries.len().hash(&mut h);
        for q in &self.saved_dax_queries {
            q.name.hash(&mut h);
            q.query.hash(&mut h);
        }

        let mut formulas: Vec<_> = self.dax_table_formulas.iter().collect();
        formulas.sort_by(|a, b| a.0.cmp(b.0));
        formulas.len().hash(&mut h);
        for (k, v) in formulas {
            k.hash(&mut h);
            v.hash(&mut h);
        }

        h.finish()
    }

    fn mark_clean(&mut self) {
        self.saved_fingerprint = self.project_fingerprint();
    }

    fn is_dirty(&self) -> bool {
        self.project_fingerprint() != self.saved_fingerprint
    }

    fn request_or_run_discard(&mut self, action: PendingDiscardAction, ctx: &egui::Context) {
        let needs_warn = match action {
            PendingDiscardAction::CloseApp => self.is_dirty() || self.query_editor.is_some(),
            _ => self.is_dirty(),
        };
        if needs_warn {
            self.pending_discard = Some(action);
        } else {
            self.execute_discard_action(action, ctx);
        }
    }

    fn execute_discard_action(&mut self, action: PendingDiscardAction, ctx: &egui::Context) {
        match action {
            PendingDiscardAction::CloseApp => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            PendingDiscardAction::NewBlank => self.new_blank_project(),
            PendingDiscardAction::OpenProjectDialog => self.open_project_dialog(),
            PendingDiscardAction::OpenPbixDialog => self.open_pbix_dialog(),
            PendingDiscardAction::OpenRecentPbix(p) => self.load_pbix_path(&p),
            PendingDiscardAction::OpenRecentProject(p) => self.load_project_path(&p),
            PendingDiscardAction::NewDatabaseFromStart => {
                self.new_blank_project();
                self.import_dialog = Some(ImportDialog::open_database());
            }
            PendingDiscardAction::NewManualFromStart => {
                self.new_blank_project();
                self.import_dialog = Some(ImportDialog::open_manual());
            }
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
        self.dax_table_formulas.clear();
        self.measures.clear();
        self.saved_dax_queries.clear();
        self.active_dax_query_idx = None;
        self.dax_query_name = "Consulta 1".into();
        self.dax_query_result = None;
        self.active_page = 0;
        self.active_data_table = 0;
        self.selected_visual = None;
        self.status_error = None;
        self.active_filters.clear();
        self.model_state.positions.clear();
        self.model_state.relationships.clear();
        self.view_mode = ViewMode::Report;
        self.show_start_screen = false;
        self.mark_clean();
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
                self.mark_clean();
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
                self.mark_clean();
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

    fn save_project_dialog(&mut self) -> bool {
        let prefer_pbix = self.doc.file_name.to_lowercase().ends_with(".pbix")
            && self.doc.file_name != "NuevoProyecto.pbix";
        self.save_project_dialog_with_ext(prefer_pbix)
    }

    fn save_project_dialog_with_ext(&mut self, default_pbix: bool) -> bool {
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
                    self.mark_clean();
                    let kind = if is_pbix {
                        RecentKind::Pbix
                    } else {
                        RecentKind::Project
                    };
                    self.settings.push_recent(path, kind);
                    return true;
                }
                Err(err) => self.status_error = Some(err),
            }
        }
        false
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
                self.mark_clean();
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

        let dax_queries_json: Vec<serde_json::Value> = self
            .saved_dax_queries
            .iter()
            .map(|q| serde_json::json!({ "name": q.name, "query": q.query }))
            .collect();

        let root = serde_json::json!({
            "version": 1,
            "file_name": self.doc.file_name,
            "pages": pages,
            "tables": tables,
            "measures": measures,
            "relationships": rels,
            "dax_queries": dax_queries_json,
            "dax_table_formulas": self.dax_table_formulas,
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

        let mut saved_dax_queries = Vec::new();
        if let Some(dq_arr) = root.get("dax_queries").and_then(|v| v.as_array()) {
            for item in dq_arr {
                if let (Some(name), Some(query)) = (
                    item.get("name").and_then(|x| x.as_str()),
                    item.get("query").and_then(|x| x.as_str()),
                ) {
                    saved_dax_queries.push(SavedDaxQuery {
                        name: name.to_string(),
                        query: query.to_string(),
                    });
                }
            }
        }
        let mut dax_table_formulas = std::collections::HashMap::new();
        if let Some(map) = root.get("dax_table_formulas").and_then(|v| v.as_object()) {
            for (k, v) in map {
                if let Some(f) = v.as_str() {
                    dax_table_formulas.insert(k.clone(), f.to_string());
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
        self.dax_table_formulas = dax_table_formulas;
        self.apply_queries();
        self.measures = measures;
        self.saved_dax_queries = saved_dax_queries;
        self.active_dax_query_idx = None;
        self.dax_query_result = None;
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

    fn add_import_result(&mut self, res: ImportResult) {
        let mut first_idx = self.queries.len();
        let mut name_map = std::collections::HashMap::new();
        for mut q in res.queries {
            let orig = q.name.clone();
            let name = unique_name(&q.name, |n| {
                self.queries.iter().any(|x| x.name == n)
                    || self.dax_tables.iter().any(|x| x.name == n)
            });
            name_map.insert(orig.to_ascii_lowercase(), name.clone());
            q.name = name;
            self.queries.push(q);
        }
        for mut rel in res.relationships {
            if let Some(mapped) = name_map.get(&rel.from_table.to_ascii_lowercase()) {
                rel.from_table = mapped.clone();
            }
            if let Some(mapped) = name_map.get(&rel.to_table.to_ascii_lowercase()) {
                rel.to_table = mapped.clone();
            }
            let (Some((from_table, from_col)), Some((to_table, to_col))) = (
                resolve_canonical_table_col(
                    &self.queries,
                    &self.loaded_tables,
                    &rel.from_table,
                    &rel.from_col,
                ),
                resolve_canonical_table_col(
                    &self.queries,
                    &self.loaded_tables,
                    &rel.to_table,
                    &rel.to_col,
                ),
            ) else {
                continue;
            };
            if from_table == to_table {
                continue;
            }
            rel.from_table = from_table;
            rel.from_col = from_col;
            rel.to_table = to_table;
            rel.to_col = to_col;
            if !self.model_state.relationships.contains(&rel) {
                self.model_state.relationships.push(rel);
            }
        }
        if first_idx >= self.queries.len() {
            first_idx = self.queries.len().saturating_sub(1);
        }
        if res.open_editor && !self.queries.is_empty() {
            self.query_editor = Some(QueryEditor::new(self.queries.clone(), first_idx));
        } else {
            self.apply_queries();
            if !self.loaded_tables.is_empty() {
                self.active_data_table = self.loaded_tables.len() - 1;
                self.view_mode = ViewMode::Data;
            }
        }
        if self.status_error.is_none() {
            self.status_error = res.warning;
        }
    }

    fn add_queries(&mut self, incoming: Vec<Query>, open_editor: bool) {
        self.add_import_result(ImportResult {
            queries: incoming,
            relationships: Vec::new(),
            open_editor,
            warning: None,
        });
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
        let title = if self.is_dirty() {
            format!("PowerData - *{} (sin guardar)", self.doc.file_name)
        } else {
            format!("PowerData - {}", self.doc.file_name)
        };
        if title != self.last_window_title {
            self.last_window_title = title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            if self.is_dirty() || self.query_editor.is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.pending_discard = Some(PendingDiscardAction::CloseApp);
            }
        }

        self.apply_theme(ctx);
        self.handle_keyboard_shortcuts(ctx);

        // Start screen (Menú inicial)
        if self.show_start_screen {
            self.render_start_screen(ctx);
            if let Some(dlg) = &mut self.import_dialog {
                if let Some(result) = dlg.show(ctx) {
                    self.import_dialog = None;
                    if let Some(res) = result {
                        self.add_import_result(res);
                    }
                }
            }
            self.show_settings_modal(ctx);
            self.show_unsaved_warning_modal(ctx);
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
            self.show_unsaved_warning_modal(ctx);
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
                        .button("Inicio")
                        .on_hover_text("Volver al menú inicial")
                        .clicked()
                    {
                        self.show_start_screen = true;
                    }

                    ui.menu_button("Abrir", |ui| {
                        if ui.button("Proyecto PowerData (.pdata)...").clicked() {
                            ui.close_menu();
                            self.request_or_run_discard(
                                PendingDiscardAction::OpenProjectDialog,
                                ctx,
                            );
                        }
                        if ui.button("Archivo Power BI (.pbix / .pbit)...").clicked() {
                            ui.close_menu();
                            self.request_or_run_discard(PendingDiscardAction::OpenPbixDialog, ctx);
                        }
                    });

                    ui.menu_button("Guardar", |ui| {
                        if ui.button("Guardar como Proyecto (.pdata)...").clicked() {
                            ui.close_menu();
                            let _ = self.save_project_dialog_with_ext(false);
                        }
                        if ui.button("Guardar como Power BI (.pbix)...").clicked() {
                            ui.close_menu();
                            let _ = self.save_project_dialog_with_ext(true);
                        }
                    });

                    ui.menu_button("Obtener datos", |ui| {
                        if ui.button("Texto o CSV...").clicked() {
                            ui.close_menu();
                            self.open_csv_dialog();
                        }
                        if ui.button("Libro de Excel...").clicked() {
                            ui.close_menu();
                            self.open_excel_dialog();
                        }
                        if ui.button("Archivo JSON...").clicked() {
                            ui.close_menu();
                            self.open_json_dialog();
                        }
                        if ui.button("Base de datos (SQL)...").clicked() {
                            ui.close_menu();
                            self.import_dialog = Some(ImportDialog::open_database());
                        }
                        ui.separator();
                        if ui.button("Especificar datos (Pegar)...").clicked() {
                            ui.close_menu();
                            self.import_dialog = Some(ImportDialog::open_manual());
                        }
                    });

                    if ui
                        .add_enabled(
                            self.loaded_tables.len() >= 2,
                            egui::Button::new("Combinar"),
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
                            egui::Button::new("Transformar datos"),
                        )
                        .clicked()
                    {
                        self.query_editor = Some(QueryEditor::new(
                            self.queries.clone(),
                            self.active_data_table,
                        ));
                    }

                    if ui
                        .add_enabled(!self.queries.is_empty(), egui::Button::new("Actualizar"))
                        .clicked()
                    {
                        let mut refresh_err = None;
                        for q in &mut self.queries {
                            if let Err(e) = q.refresh() {
                                if refresh_err.is_none() {
                                    refresh_err = Some(format!("Error al actualizar '{}': {e}", q.name));
                                }
                            }
                        }
                        self.apply_queries();
                        if let Some(e) = refresh_err {
                            self.status_error = Some(e);
                        }
                    }

                    if ui.button("Medida DAX").clicked() {
                        let tname = field_tables_first(&self.loaded_tables, &self.doc.tables);
                        self.dax_modal = Some(DaxModal {
                            kind: DaxKind::Measure,
                            target_table: tname.clone(),
                            formula: format!("Total = SUM({tname}[Columna])"),
                            error: None,
                            editing_index: None,
                        });
                    }

                    if ui.button("Tabla DAX").clicked() {
                        self.dax_modal = Some(DaxModal {
                            kind: DaxKind::Table,
                            target_table: String::new(),
                            formula: "Calendario = CALENDAR(DATE(2024,1,1), DATE(2024,12,31))".into(),
                            error: None,
                            editing_index: None,
                        });
                    }

                    ui.separator();
                    if self.is_dirty() {
                        ui.label(
                            egui::RichText::new(format!("{} *", self.doc.file_name)).strong(),
                        );
                        ui.colored_label(
                            egui::Color32::from_rgb(217, 155, 38),
                            egui::RichText::new("Sin guardar").small(),
                        );
                    } else {
                        ui.label(egui::RichText::new(&self.doc.file_name).strong());
                    }

                    if let Some(err) = &self.status_error {
                        ui.separator();
                        ui.colored_label(err_color(ui), err);
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(8.0);
                        if ui
                            .button("Config")
                            .on_hover_text("Configuración de apariencia e inicio")
                            .clicked()
                        {
                            self.show_settings_modal = true;
                        }
                        let theme_lbl = match self.settings.theme {
                            ThemeMode::Dark => "Claro",
                            ThemeMode::Light => "Oscuro",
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

        // Left Rail (Report / Data / Model / DAX)
        egui::SidePanel::left("left_rail")
            .exact_width(76.0)
            .resizable(false)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(10.0);
                    let rail_size = egui::vec2(64.0, 42.0);
                    let accent = self.brand_color();
                    let sel_fg = self.selected_text_color();
                    let mut draw_rail = |label: &str, mode: ViewMode, tip: &str| {
                        let active = self.view_mode == mode;
                        let rt = egui::RichText::new(label).size(12.5);
                        let rt = if active { rt.strong().color(sel_fg) } else { rt };
                        let resp = ui
                            .add_sized(rail_size, egui::Button::new(rt).selected(active))
                            .on_hover_text(tip);
                        if active {
                            let bar = egui::Rect::from_min_max(
                                egui::pos2(resp.rect.min.x - 4.0, resp.rect.min.y + 4.0),
                                egui::pos2(resp.rect.min.x - 1.0, resp.rect.max.y - 4.0),
                            );
                            ui.painter().rect_filled(bar, 1.0, accent);
                        }
                        if resp.clicked() {
                            self.view_mode = mode;
                        }
                        ui.add_space(6.0);
                    };
                    draw_rail("Informe", ViewMode::Report, "Vista de Informe (Ctrl+1)");
                    draw_rail("Datos", ViewMode::Data, "Vista de Datos (Ctrl+2)");
                    draw_rail("Modelo", ViewMode::Model, "Vista de Modelo ER (Ctrl+3)");
                    draw_rail("DAX", ViewMode::Dax, "Vista de Consultas DAX (Ctrl+4)");
                });
            });

        // Right Panels: Searchable Fields + Contextual Inspector
        let field_tables = self.all_field_tables();
        egui::SidePanel::right("right_panels")
            .default_width(300.0)
            .min_width(250.0)
            .show(ctx, |ui| {
                ui.heading("Campos");
                ui.add(
                    egui::TextEdit::singleline(&mut self.fields_filter)
                        .hint_text("Buscar tabla, columna o medida...")
                        .desired_width(ui.available_width()),
                );
                ui.separator();
                let fields_max_h = if self.view_mode == ViewMode::Report && self.selected_visual.is_some() {
                    160.0
                } else {
                    230.0
                };
                let filter_q = self.fields_filter.trim().to_ascii_lowercase();
                egui::ScrollArea::vertical()
                    .id_salt("fields_scroll")
                    .max_height(fields_max_h)
                    .show(ui, |ui| {
                        if field_tables.is_empty() {
                            ui.weak("No se detectaron tablas.");
                        } else {
                            let mut open_query_idx: Option<usize> = None;
                            let mut open_dax_table_idx: Option<usize> = None;
                            let mut refresh_query_idx: Option<usize> = None;
                            let mut export_table_idx: Option<usize> = None;
                            let mut delete_table_name: Option<String> = None;
                            let mut delete_measure: Option<(String, String)> = None;
                            let mut edit_measure_idx: Option<usize> = None;
                            for table in &field_tables {
                                let t_matches = filter_q.is_empty()
                                    || table.name.to_ascii_lowercase().contains(&filter_q);
                                let visible_cols: Vec<&String> = table
                                    .columns
                                    .iter()
                                    .filter(|c| t_matches || c.to_ascii_lowercase().contains(&filter_q))
                                    .collect();
                                if !t_matches && visible_cols.is_empty() {
                                    continue;
                                }
                                let hdr = egui::CollapsingHeader::new(table.name.as_str())
                                    .default_open(true)
                                    .show(ui, |ui| {
                                        for col in visible_cols {
                                            let m_pos = self
                                                .measures
                                                .iter()
                                                .position(|m| m.table == table.name && &m.name == col);
                                            if let Some(mi) = m_pos {
                                                let expr_tip = self.measures[mi].expression.clone();
                                                let lbl = ui
                                                    .add(
                                                        egui::Label::new(format!("[M] {col}"))
                                                            .sense(egui::Sense::click()),
                                                    )
                                                    .on_hover_text(format!("{col} = {expr_tip}\n(Clic para editar)"));
                                                if lbl.clicked() {
                                                    edit_measure_idx = Some(mi);
                                                }
                                                lbl.context_menu(|ui| {
                                                    if ui.button("Editar medida (DAX)...").clicked() {
                                                        edit_measure_idx = Some(mi);
                                                        ui.close_menu();
                                                    }
                                                    if ui.button("Eliminar medida").clicked() {
                                                        delete_measure = Some((
                                                            table.name.clone(),
                                                            col.clone(),
                                                        ));
                                                        ui.close_menu();
                                                    }
                                                });
                                            } else {
                                                ui.label(format!("  - {col}"));
                                            }
                                        }
                                    });
                                hdr.header_response.context_menu(|ui| {
                                    let first_col = table
                                        .columns
                                        .first()
                                        .cloned()
                                        .unwrap_or_else(|| "Columna".into());
                                    if ui.button("Nueva medida (DAX)...").clicked() {
                                        self.dax_modal = Some(DaxModal {
                                            kind: DaxKind::Measure,
                                            target_table: table.name.clone(),
                                            formula: format!(
                                                "Total {first_col} = SUM({}[{first_col}])",
                                                table.name
                                            ),
                                            error: None,
                                            editing_index: None,
                                        });
                                        ui.close_menu();
                                    }
                                    if ui.button("Nueva columna (DAX)...").clicked() {
                                        self.dax_modal = Some(DaxModal {
                                            kind: DaxKind::Column,
                                            target_table: table.name.clone(),
                                            formula: format!(
                                                "NuevaColumna = IF({}[{first_col}] <> BLANK(), \"OK\", \"Vacío\")",
                                                table.name
                                            ),
                                            error: None,
                                            editing_index: None,
                                        });
                                        ui.close_menu();
                                    }
                                    if ui.button("Nueva tabla (DAX)...").clicked() {
                                        self.dax_modal = Some(DaxModal {
                                            kind: DaxKind::Table,
                                            target_table: table.name.clone(),
                                            formula: format!(
                                                "Resumen_{} = SUMMARIZE({}, {}[{first_col}], \"Conteo\", COUNTROWS({}))",
                                                table.name, table.name, table.name, table.name
                                            ),
                                            error: None,
                                            editing_index: None,
                                        });
                                        ui.close_menu();
                                    }
                                    if let Some(ti) =
                                        self.loaded_tables.iter().position(|t| t.name == table.name)
                                    {
                                        ui.separator();
                                        if ui.button("Exportar a CSV...").clicked() {
                                            export_table_idx = Some(ti);
                                            ui.close_menu();
                                        }
                                    }
                                    if let Some(qi) =
                                        self.queries.iter().position(|q| q.name == table.name)
                                    {
                                        if ui.button("Editar consulta (Power Query)").clicked() {
                                            open_query_idx = Some(qi);
                                            ui.close_menu();
                                        }
                                        if ui.button("Actualizar datos").clicked() {
                                            refresh_query_idx = Some(qi);
                                            ui.close_menu();
                                        }
                                    } else if let Some(di) =
                                        self.dax_tables.iter().position(|t| t.name == table.name)
                                    {
                                        if ui.button("Editar fórmula DAX...").clicked() {
                                            open_dax_table_idx = Some(di);
                                            ui.close_menu();
                                        }
                                    }
                                    let is_user_table = self.queries.iter().any(|q| q.name == table.name)
                                        || self.dax_tables.iter().any(|t| t.name == table.name);
                                    if is_user_table {
                                        ui.separator();
                                        if ui.button("Eliminar tabla").clicked() {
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
                            if let Some(di) = open_dax_table_idx {
                                self.open_edit_dax_table(di);
                            }
                            if let Some(mi) = edit_measure_idx {
                                self.open_edit_measure(mi);
                            }
                            if let Some(qi) = refresh_query_idx {
                                let refresh_err = self.queries.get_mut(qi).and_then(|q| {
                                    q.refresh()
                                        .err()
                                        .map(|e| format!("Error al actualizar '{}': {e}", q.name))
                                });
                                self.apply_queries();
                                if let Some(e) = refresh_err {
                                    self.status_error = Some(e);
                                }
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
                    ViewMode::Dax => {
                        ui.heading("Consultas DAX");
                        ui.separator();
                        self.render_dax_inspector(ui);
                    }
                }
            });

        // Bottom Status Bar (clean-ui desktop bar)
        egui::TopBottomPanel::bottom("status_bar")
            .exact_height(24.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let total_rows: usize = self.loaded_tables.iter().map(|t| t.row_count()).sum();
                    ui.weak(&self.doc.file_name);
                    ui.separator();
                    ui.weak(format!(
                        "{} tablas ({} filas)",
                        self.loaded_tables.len(),
                        total_rows
                    ));
                    ui.separator();
                    ui.weak(format!("{} relaciones", self.model_state.relationships.len()));
                    let active_f: usize = self
                        .active_filters
                        .values()
                        .filter(|s| !s.is_empty())
                        .count();
                    if active_f > 0 {
                        ui.separator();
                        ui.colored_label(self.brand_color(), format!("{active_f} filtros activos"));
                        if ui.small_button("Limpiar filtros").clicked() {
                            self.active_filters.clear();
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.weak(format!("Zoom: {}%", (self.settings.ui_scale * 100.0).round()));
                    });
                });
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
                            .button("+ Nueva página")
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
                            if ui.button("Limpiar filtros").clicked() {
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
            ViewMode::Dax => self.render_dax_view(ui),
        });

        // Modal import dialog (if active)
        if let Some(dlg) = &mut self.import_dialog {
            if let Some(result) = dlg.show(ctx) {
                self.import_dialog = None;
                if let Some(res) = result {
                    self.add_import_result(res);
                }
            }
        }

        // Modal DAX editor (if active)
        self.show_dax_modal(ctx);

        // Modal Combine / Merge / Append (if active)
        self.show_combine_modal(ctx);

        // Modal Settings (if active)
        self.show_settings_modal(ctx);

        // Modal unsaved changes warning (if active)
        self.show_unsaved_warning_modal(ctx);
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
            if self.pending_discard.is_some() {
                self.pending_discard = None;
                return;
            }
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

        let (ctrl, k1, k2, k3, k4, ks, ko, kplus, kminus, k0, kdel) = ctx.input(|i| {
            (
                i.modifiers.ctrl || i.modifiers.command,
                i.key_pressed(egui::Key::Num1),
                i.key_pressed(egui::Key::Num2),
                i.key_pressed(egui::Key::Num3),
                i.key_pressed(egui::Key::Num4),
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
        } else if ctrl && k4 && !self.show_start_screen {
            self.view_mode = ViewMode::Dax;
        } else if ctrl && ks && !self.show_start_screen {
            let _ = self.save_project_dialog();
        } else if ctrl && ko {
            self.request_or_run_discard(PendingDiscardAction::OpenProjectDialog, ctx);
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
        visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(4);
        visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(4);
        visuals.widgets.active.corner_radius = egui::CornerRadius::same(4);
        visuals.window_corner_radius = egui::CornerRadius::same(6);

        if !self.settings.high_contrast {
            match self.settings.theme {
                ThemeMode::Dark => {
                    visuals.extreme_bg_color = egui::Color32::from_rgb(24, 24, 27);
                    visuals.panel_fill = egui::Color32::from_rgb(31, 31, 35);
                    visuals.window_fill = egui::Color32::from_rgb(31, 31, 35);
                    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(39, 39, 42);
                    visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(39, 39, 42);
                    visuals.widgets.inactive.bg_stroke =
                        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(52, 52, 60));
                    visuals.window_stroke =
                        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(52, 52, 60));
                }
                ThemeMode::Light => {
                    visuals.extreme_bg_color = egui::Color32::from_rgb(244, 244, 245);
                    visuals.panel_fill = egui::Color32::WHITE;
                    visuals.window_fill = egui::Color32::WHITE;
                    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(236, 236, 240);
                    visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(236, 236, 240);
                    visuals.widgets.inactive.bg_stroke =
                        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(212, 212, 216));
                    visuals.window_stroke =
                        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(212, 212, 216));
                }
            }
        }

        let (sel_bg, sel_fg, hover_border) = match (self.settings.theme, self.settings.high_contrast) {
            (ThemeMode::Dark, true) => (
                egui::Color32::from_rgb(255, 230, 0),
                egui::Color32::BLACK,
                egui::Color32::from_rgb(255, 230, 0),
            ),
            (ThemeMode::Dark, false) => (
                egui::Color32::from_rgb(229, 169, 18),
                egui::Color32::BLACK,
                egui::Color32::from_rgb(229, 169, 18),
            ),
            (ThemeMode::Light, true) => (
                egui::Color32::from_rgb(0, 75, 170),
                egui::Color32::WHITE,
                egui::Color32::from_rgb(0, 75, 170),
            ),
            (ThemeMode::Light, false) => (
                egui::Color32::from_rgb(29, 95, 167),
                egui::Color32::WHITE,
                egui::Color32::from_rgb(29, 95, 167),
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
                        if ui.button("Configuración").clicked() {
                            self.show_settings_modal = true;
                        }
                        let theme_lbl = match self.settings.theme {
                            ThemeMode::Dark => "Modo claro",
                            ThemeMode::Light => "Modo oscuro",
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
                                .add_sized(btn_size, egui::Button::new("Nuevo proyecto en blanco"))
                                .clicked()
                            {
                                self.request_or_run_discard(PendingDiscardAction::NewBlank, ctx);
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("Abrir proyecto (.pdata)..."))
                                .clicked()
                            {
                                self.request_or_run_discard(
                                    PendingDiscardAction::OpenProjectDialog,
                                    ctx,
                                );
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("Abrir archivo .pbix / .pbit..."))
                                .clicked()
                            {
                                self.request_or_run_discard(
                                    PendingDiscardAction::OpenPbixDialog,
                                    ctx,
                                );
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("Importar CSV / Texto..."))
                                .clicked()
                            {
                                self.open_csv_dialog();
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("Importar libro de Excel..."))
                                .clicked()
                            {
                                self.open_excel_dialog();
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("Importar archivo JSON..."))
                                .clicked()
                            {
                                self.open_json_dialog();
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(
                                    btn_size,
                                    egui::Button::new("Base de datos (SQL)..."),
                                )
                                .clicked()
                            {
                                self.request_or_run_discard(
                                    PendingDiscardAction::NewDatabaseFromStart,
                                    ctx,
                                );
                            }
                            cols[0].add_space(6.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("Especificar datos manualmente..."))
                                .clicked()
                            {
                                self.request_or_run_discard(
                                    PendingDiscardAction::NewManualFromStart,
                                    ctx,
                                );
                            }
                            cols[0].add_space(12.0);
                            cols[0].separator();
                            cols[0].add_space(8.0);
                            if cols[0]
                                .add_sized(btn_size, egui::Button::new("Continuar donde lo dejé"))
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
                                        RecentKind::Pbix => self.request_or_run_discard(
                                            PendingDiscardAction::OpenRecentPbix(item.path),
                                            ctx,
                                        ),
                                        RecentKind::Csv => self.open_csv_path(item.path),
                                        RecentKind::Excel => self.open_excel_path(item.path),
                                        RecentKind::Json => self.open_json_path(item.path),
                                        RecentKind::Project => self.request_or_run_discard(
                                            PendingDiscardAction::OpenRecentProject(item.path),
                                            ctx,
                                        ),
                                    }
                                }
                            }
                        });
                    });
            });
        });
    }

    fn show_unsaved_warning_modal(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending_discard.as_ref() else {
            return;
        };
        let is_close = matches!(action, PendingDiscardAction::CloseApp);
        let save_label = if is_close {
            "Guardar y cerrar"
        } else {
            "Guardar y continuar"
        };
        let discard_label = if is_close {
            "Cerrar sin guardar"
        } else {
            "Descartar cambios"
        };
        let detail = if is_close {
            "Si cierras la ventana ahora, perderás las modificaciones no guardadas."
        } else {
            "Si continúas sin guardar, se reemplazará el proyecto actual y perderás las modificaciones no guardadas."
        };
        let has_editor = self.query_editor.is_some();

        let mut open = true;
        let mut choice: Option<u8> = None;
        egui::Window::new("Cambios sin guardar")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(400.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                ui.colored_label(
                    egui::Color32::from_rgb(217, 155, 38),
                    egui::RichText::new(format!(
                        "Hay cambios sin guardar en '{}'.",
                        self.doc.file_name
                    ))
                    .strong(),
                );
                ui.add_space(6.0);
                ui.label(detail);
                if has_editor {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "También hay cambios pendientes abiertos en el editor de Power Query.",
                        )
                        .small()
                        .weak(),
                    );
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button(save_label).clicked() {
                        choice = Some(1);
                    }
                    if ui.button(discard_label).clicked() {
                        choice = Some(2);
                    }
                    if ui.button("Cancelar").clicked() {
                        choice = Some(0);
                    }
                });
            });

        if !open || choice == Some(0) {
            self.pending_discard = None;
            return;
        }
        match choice {
            Some(1) => {
                if self.save_project_dialog() {
                    if let Some(act) = self.pending_discard.take() {
                        self.execute_discard_action(act, ctx);
                    }
                }
            }
            Some(2) => {
                if let Some(act) = self.pending_discard.take() {
                    self.execute_discard_action(act, ctx);
                }
            }
            _ => {}
        }
    }

    fn show_settings_modal(&mut self, ctx: &egui::Context) {
        if !self.show_settings_modal {
            return;
        }
        let mut open = true;
        egui::Window::new("Configuración de PowerData")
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
                    ui.radio_value(&mut self.settings.theme, ThemeMode::Dark, "Modo oscuro");
                    ui.radio_value(&mut self.settings.theme, ThemeMode::Light, "Modo claro");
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
                ui.label(egui::RichText::new("Formato numérico en visuales").strong());
                ui.add_space(4.0);
                let prev_dec = self.settings.visual_decimals;
                ui.add_enabled_ui(!self.settings.visual_show_all_decimals, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Decimales:");
                        for d in [0u8, 2, 4, 6] {
                            let sel = self.settings.visual_decimals == d;
                            if ui.selectable_label(sel, format!("{d}")).clicked() {
                                self.settings.visual_decimals = d;
                            }
                        }
                        ui.add(
                            egui::DragValue::new(&mut self.settings.visual_decimals)
                                .range(0..=10)
                                .speed(0.1),
                        );
                    });
                });
                if self.settings.visual_decimals != prev_dec {
                    self.settings.save();
                }
                if ui
                    .checkbox(
                        &mut self.settings.visual_show_all_decimals,
                        "Mostrar siempre todos los decimales (No recomendado)",
                    )
                    .changed()
                {
                    self.settings.save();
                }
                if self.settings.visual_show_all_decimals {
                    ui.label(
                        egui::RichText::new(
                            "Puede mostrar ruido de punto flotante (p. ej. .0395000004) y desbordar las etiquetas de los gráficos.",
                        )
                        .small()
                        .color(egui::Color32::from_rgb(217, 155, 38)),
                    );
                }
                let sample = 1262979.0395000004;
                let formatted = format_visual_num_with(sample, self.settings.visual_number_format());
                ui.label(
                    egui::RichText::new(format!("Ejemplo: {sample} -> {formatted}")).weak(),
                );

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                egui::CollapsingHeader::new("Atajos de teclado")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.label("Ctrl+1 / 2 / 3 / 4 — Cambiar entre Informe, Datos, Modelo y DAX");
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

        egui::Window::new("Combinar o Anexar consultas")
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut modal.mode, CombineMode::Merge, "Combinar (JOIN)");
                    ui.radio_value(&mut modal.mode, CombineMode::Append, "Anexar (UNION)");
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
                    if ui.button("Crear tabla").clicked() {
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
            ui.label(egui::RichText::new(&table.name).strong().size(15.0));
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
                .add_sized(btn_size, egui::Button::new("+ Nueva columna (DAX)"))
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
                    editing_index: None,
                });
            }
            ui.add_space(4.0);
            if ui
                .add_sized(btn_size, egui::Button::new("Nueva medida (DAX)"))
                .clicked()
            {
                self.dax_modal = Some(DaxModal {
                    kind: DaxKind::Measure,
                    target_table: table.name.clone(),
                    formula: format!("Total {first_col} = SUM({}[{first_col}])", table.name),
                    error: None,
                    editing_index: None,
                });
            }
            ui.add_space(4.0);
            if ui
                .add_sized(btn_size, egui::Button::new("Nueva tabla (DAX)"))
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
                    editing_index: None,
                });
            }

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            if let Some(qi) = self.queries.iter().position(|q| q.name == table.name) {
                if ui
                    .add_sized(btn_size, egui::Button::new("Transformar en Power Query"))
                    .clicked()
                {
                    self.query_editor = Some(QueryEditor::new(self.queries.clone(), qi));
                }
                ui.add_space(4.0);
            } else if let Some(di) = self.dax_tables.iter().position(|t| t.name == table.name) {
                if ui
                    .add_sized(btn_size, egui::Button::new("Editar fórmula DAX"))
                    .clicked()
                {
                    self.open_edit_dax_table(di);
                }
                ui.add_space(4.0);
            }
            if ui
                .add_sized(btn_size, egui::Button::new("Exportar tabla a CSV"))
                .clicked()
            {
                self.export_table_csv_dialog(self.active_data_table);
            }

            let table_measures: Vec<(usize, Measure)> = self
                .measures
                .iter()
                .enumerate()
                .filter(|(_, m)| m.table == table.name)
                .map(|(i, m)| (i, m.clone()))
                .collect();
            if !table_measures.is_empty() {
                ui.add_space(8.0);
                ui.separator();
                ui.label(egui::RichText::new("Medidas DAX de esta tabla:").strong());
                let mut remove_idx: Option<usize> = None;
                let mut edit_idx: Option<usize> = None;
                for (mi, m) in table_measures {
                    ui.horizontal(|ui| {
                        ui.label(format!("[M] {}", m.name))
                            .on_hover_text(format!("{} = {}", m.name, m.expression));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("x").on_hover_text("Eliminar medida").clicked() {
                                remove_idx = Some(mi);
                            }
                            if ui.small_button("Editar").on_hover_text("Editar fórmula DAX").clicked() {
                                edit_idx = Some(mi);
                            }
                        });
                    });
                }
                if let Some(ei) = edit_idx {
                    self.open_edit_measure(ei);
                } else if let Some(rm) = remove_idx {
                    self.measures.remove(rm);
                }
            }
        } else {
            ui.weak("Importa un CSV, Excel o JSON para ver las herramientas de tabla.");
            ui.add_space(8.0);
            if ui
                .add_sized(btn_size, egui::Button::new("Importar CSV..."))
                .clicked()
            {
                self.open_csv_dialog();
            }
            ui.add_space(4.0);
            if ui
                .add_sized(btn_size, egui::Button::new("Importar Excel..."))
                .clicked()
            {
                self.open_excel_dialog();
            }
            ui.add_space(4.0);
            if ui
                .add_sized(btn_size, egui::Button::new("Importar JSON..."))
                .clicked()
            {
                self.open_json_dialog();
            }
            ui.add_space(4.0);
            if ui
                .add_sized(btn_size, egui::Button::new("Base de datos (SQL)..."))
                .clicked()
            {
                self.import_dialog = Some(ImportDialog::open_database());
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
                egui::Button::new("+ Nueva relación").min_size(btn_size),
            )
            .clicked()
        {
            let t0 = field_tables[0].name.clone();
            let c0 = field_tables[0].columns.first().cloned().unwrap_or_default();
            let t1 = field_tables[1].name.clone();
            let c1 = field_tables[1].columns.first().cloned().unwrap_or_default();
            self.model_state.new_rel_modal = Some(ui::model_view::NewRelModal {
                editing_index: None,
                from_table: t0,
                from_col: c0,
                to_table: t1,
                to_col: c1,
                cardinality: Cardinality::ManyToOne,
            });
        }
        ui.add_space(4.0);
        if ui
            .add_sized(btn_size, egui::Button::new("Auto-ordenar diagrama"))
            .clicked()
        {
            self.model_state.positions.clear();
        }
        ui.add_space(4.0);
        if ui
            .add_sized(btn_size, egui::Button::new("Nueva tabla calculada (DAX)"))
            .clicked()
        {
            self.dax_modal = Some(DaxModal {
                kind: DaxKind::Table,
                target_table: String::new(),
                formula: "Calendario = CALENDAR(DATE(2024,1,1), DATE(2024,12,31))".into(),
                error: None,
                editing_index: None,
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
            let mut edit_idx: Option<usize> = None;
            egui::ScrollArea::vertical()
                .id_salt("rels_inspector_scroll")
                .show(ui, |ui| {
                    for (i, rel) in self.model_state.relationships.iter().enumerate() {
                        ui.group(|ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{}.{} -> {}.{}",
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
                                            .small_button("x")
                                            .on_hover_text("Eliminar relación")
                                            .clicked()
                                        {
                                            remove_idx = Some(i);
                                        }
                                        if ui
                                            .small_button("Editar")
                                            .on_hover_text("Editar relación")
                                            .clicked()
                                        {
                                            edit_idx = Some(i);
                                        }
                                    },
                                );
                            });
                        });
                    }
                });
            if let Some(i) = edit_idx {
                if let Some(rel) = self.model_state.relationships.get(i).cloned() {
                    self.model_state.new_rel_modal = Some(ui::model_view::NewRelModal {
                        editing_index: Some(i),
                        from_table: rel.from_table,
                        from_col: rel.from_col,
                        to_table: rel.to_table,
                        to_col: rel.to_col,
                        cardinality: rel.cardinality,
                    });
                }
            } else if let Some(i) = remove_idx {
                self.model_state.relationships.remove(i);
            }
        }
    }

    fn render_visual_inspector(&mut self, ui: &mut egui::Ui, field_tables: &[DataTable]) {
        let mut delete_id: Option<String> = None;
        let mut duplicate_id: Option<String> = None;
        let mut edit_measure_idx: Option<usize> = None;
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

                let page_dims = self
                    .doc
                    .pages
                    .get(self.active_page)
                    .map(|p| (p.width, p.height))
                    .unwrap_or((1280.0, 720.0));
                if let Some(v) = self.doc.pages.get_mut(self.active_page).and_then(|p| {
                    self.selected_visual
                        .as_ref()
                        .and_then(|id| p.visuals.iter_mut().find(|v| &v.id == id))
                }) {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Propiedades").strong().size(14.5));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button("Eliminar")
                                .on_hover_text("Eliminar visual (Supr)")
                                .clicked()
                            {
                                delete_id = Some(v.id.clone());
                            }
                            if ui
                                .small_button("Duplicar")
                                .on_hover_text("Crear copia de este visual")
                                .clicked()
                            {
                                duplicate_id = Some(v.id.clone());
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
                                    ui.menu_button("+ Agregar", |ui| {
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
                                        if measure_refs.contains(qref.as_str()) {
                                            if ui
                                                .small_button("Editar")
                                                .on_hover_text("Editar fórmula de esta medida DAX")
                                                .clicked()
                                            {
                                                edit_measure_idx = self
                                                    .measures
                                                    .iter()
                                                    .position(|m| format!("{}.{}", m.table, m.name) == *qref);
                                            }
                                            ui.weak("DAX");
                                        } else {
                                            egui::ComboBox::from_id_salt(("agg", i))
                                                .width(86.0)
                                                .selected_text(func.label())
                                                .show_ui(ui, |ui| {
                                                    for a in AggFunc::ALL {
                                                        ui.selectable_value(func, a, a.label());
                                                    }
                                                });
                                        }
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
                    egui::CollapsingHeader::new("Dar formato")
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.checkbox(&mut v.format.show_title, "Mostrar título");
                            ui.checkbox(&mut v.format.show_labels, "Mostrar etiquetas de datos");
                            ui.horizontal_wrapped(|ui| {
                                ui.label("X:");
                                ui.add(egui::DragValue::new(&mut v.x).range(0.0..=page_dims.0).speed(2.0));
                                ui.label("Y:");
                                ui.add(egui::DragValue::new(&mut v.y).range(0.0..=page_dims.1).speed(2.0));
                                ui.label("Ancho:");
                                ui.add(egui::DragValue::new(&mut v.width).range(120.0..=page_dims.0).speed(2.0));
                                ui.label("Alto:");
                                ui.add(egui::DragValue::new(&mut v.height).range(70.0..=page_dims.1).speed(2.0));
                            });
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
                    egui::CollapsingHeader::new("+ Agregar otro visual")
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
        } else if let Some(id) = duplicate_id {
            if let Some(page) = self.doc.pages.get_mut(self.active_page) {
                if let Some(src) = page.visuals.iter().find(|v| v.id == id).cloned() {
                    let mut copy = src;
                    copy.id = format!("custom_{}", self.next_visual_seq);
                    self.next_visual_seq += 1;
                    copy.x = (copy.x + 24.0).clamp(0.0, (page.width - copy.width).max(0.0));
                    copy.y = (copy.y + 24.0).clamp(0.0, (page.height - copy.height).max(0.0));
                    let new_id = copy.id.clone();
                    page.visuals.push(copy);
                    self.selected_visual = Some(new_id);
                }
            }
        }
        if let Some(mi) = edit_measure_idx {
            self.open_edit_measure(mi);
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
                self.settings.visual_number_format(),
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
                if ui.button("Importar CSV...").clicked() {
                    self.open_csv_dialog();
                }
                if ui.button("Importar Excel...").clicked() {
                    self.open_excel_dialog();
                }
                if ui.button("Base de datos (SQL)...").clicked() {
                    self.import_dialog = Some(ImportDialog::open_database());
                }
                if ui.button("Especificar datos...").clicked() {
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
                let mut rt = egui::RichText::new(&t.name).size(13.0);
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
                if ui.button("Exportar CSV...").clicked() {
                    self.export_table_csv_dialog(self.active_data_table);
                }
                if ui.button("Transformar datos").clicked() {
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

    fn render_dax_inspector(&mut self, ui: &mut egui::Ui) {
        let btn_size = egui::vec2(ui.available_width(), 28.0);
        ui.checkbox(&mut self.show_dax_reference, "Mostrar referencia rápida");
        ui.add_space(6.0);
        ui.separator();

        ui.label(egui::RichText::new("Medidas del modelo").strong());
        if ui.add_sized(btn_size, egui::Button::new("+ Nueva medida DAX")).clicked() {
            let tname = field_tables_first(&self.loaded_tables, &self.doc.tables);
            self.dax_modal = Some(DaxModal {
                kind: DaxKind::Measure,
                target_table: tname.clone(),
                formula: format!("Total = SUM({tname}[Columna])"),
                error: None,
                editing_index: None,
            });
        }
        if self.measures.is_empty() {
            ui.weak("No hay medidas creadas.");
        } else {
            let mut edit_mi: Option<usize> = None;
            let mut del_mi: Option<usize> = None;
            egui::ScrollArea::vertical()
                .id_salt("dax_insp_measures")
                .max_height(150.0)
                .show(ui, |ui| {
                    for (i, m) in self.measures.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("[M] {}.{}", m.table, m.name))
                                .on_hover_text(format!("{} = {}", m.name, m.expression));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("x").on_hover_text("Eliminar medida").clicked() {
                                    del_mi = Some(i);
                                }
                                if ui.small_button("Editar").clicked() {
                                    edit_mi = Some(i);
                                }
                            });
                        });
                    }
                });
            if let Some(i) = edit_mi {
                self.open_edit_measure(i);
            } else if let Some(i) = del_mi {
                self.measures.remove(i);
            }
        }

        ui.add_space(8.0);
        ui.separator();
        ui.label(egui::RichText::new("Consultas DAX guardadas").strong());
        if self.saved_dax_queries.is_empty() {
            ui.weak("Guarda consultas desde la barra superior para reutilizarlas o editarlas.");
        } else {
            let mut load_qi: Option<usize> = None;
            let mut del_qi: Option<usize> = None;
            egui::ScrollArea::vertical()
                .id_salt("dax_insp_queries")
                .max_height(160.0)
                .show(ui, |ui| {
                    for (i, q) in self.saved_dax_queries.iter().enumerate() {
                        ui.horizontal(|ui| {
                            let active = self.active_dax_query_idx == Some(i);
                            if ui
                                .selectable_label(active, &q.name)
                                .on_hover_text(&q.query)
                                .clicked()
                            {
                                load_qi = Some(i);
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("x").on_hover_text("Eliminar consulta").clicked() {
                                    del_qi = Some(i);
                                }
                            });
                        });
                    }
                });
            if let Some(i) = load_qi {
                self.active_dax_query_idx = Some(i);
                self.dax_query_name = self.saved_dax_queries[i].name.clone();
                self.dax_query_text = self.saved_dax_queries[i].query.clone();
            } else if let Some(i) = del_qi {
                self.saved_dax_queries.remove(i);
                if self.active_dax_query_idx == Some(i) {
                    self.active_dax_query_idx = None;
                } else if let Some(active) = self.active_dax_query_idx {
                    if active > i {
                        self.active_dax_query_idx = Some(active - 1);
                    }
                }
            }
        }
    }

    fn render_dax_view(&mut self, ui: &mut egui::Ui) {
        let mut run_now = ui.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(egui::Key::Enter));
        ui.horizontal_wrapped(|ui| {
            ui.heading("Consultas DAX");
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.dax_query_name)
                    .hint_text("Nombre consulta")
                    .desired_width(130.0),
            );
            if ui.button("Guardar consulta").clicked() {
                let name = if self.dax_query_name.trim().is_empty() {
                    format!("Consulta {}", self.saved_dax_queries.len() + 1)
                } else {
                    self.dax_query_name.trim().to_string()
                };
                self.dax_query_name = name.clone();
                if let Some(idx) = self.active_dax_query_idx {
                    if let Some(slot) = self.saved_dax_queries.get_mut(idx) {
                        slot.name = name;
                        slot.query = self.dax_query_text.clone();
                    }
                } else {
                    self.saved_dax_queries.push(SavedDaxQuery {
                        name,
                        query: self.dax_query_text.clone(),
                    });
                    self.active_dax_query_idx = Some(self.saved_dax_queries.len() - 1);
                }
            }
            if ui.button("+ Nueva").clicked() {
                self.active_dax_query_idx = None;
                self.dax_query_name = format!("Consulta {}", self.saved_dax_queries.len() + 1);
                self.dax_query_text = "EVALUATE\n".into();
                self.dax_query_result = None;
            }
            if ui.button("Ejecutar (Ctrl+Enter)").clicked() {
                run_now = true;
            }
            ui.menu_button("Plantillas", |ui| {
                let first_t = self
                    .loaded_tables
                    .first()
                    .map(|t| t.name.clone())
                    .unwrap_or_else(|| "Tabla".into());
                let first_c = self.first_col_of(&first_t);
                if ui.button("Tabla completa").clicked() {
                    self.dax_query_text = format!("EVALUATE\n{first_t}");
                    ui.close_menu();
                }
                if ui.button("TOPN (Primeras 10 filas)").clicked() {
                    self.dax_query_text =
                        format!("EVALUATE\nTOPN(10, {first_t}, {first_t}[{first_c}])");
                    ui.close_menu();
                }
                if ui.button("SUMMARIZE (Agrupación)").clicked() {
                    self.dax_query_text = format!(
                        "EVALUATE\nSUMMARIZE({first_t}, {first_t}[{first_c}], \"Filas\", COUNTROWS({first_t}))\nORDER BY Filas DESC"
                    );
                    ui.close_menu();
                }
                if ui.button("DEFINE MEASURE + EVALUATE").clicked() {
                    self.dax_query_text = format!(
                        "DEFINE\n    MEASURE {first_t}[TotalFilas] = COUNTROWS({first_t})\nEVALUATE\nROW(\"TotalFilas\", [TotalFilas])"
                    );
                    ui.close_menu();
                }
                if ui.button("CALENDARAUTO()").clicked() {
                    self.dax_query_text = "EVALUATE\nCALENDARAUTO()".into();
                    ui.close_menu();
                }
            });
            if let Some(Ok(tbl)) = &self.dax_query_result {
                if ui.button("Exportar CSV...").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_file_name("resultado_dax.csv")
                        .add_filter("CSV", &["csv"])
                        .save_file()
                    {
                        match tbl.to_csv().and_then(|csv| {
                            std::fs::write(&path, csv)
                                .map_err(|e| format!("Error guardando CSV: {e}"))
                        }) {
                            Ok(()) => self.status_error = None,
                            Err(e) => self.status_error = Some(e),
                        }
                    }
                }
            }
            ui.toggle_value(&mut self.show_dax_reference, "Referencia DAX");
        });
        ui.separator();

        if run_now {
            self.dax_query_result = Some(eval_dax_query(
                &self.loaded_tables,
                &self.measures,
                &self.model_state.relationships,
                &self.dax_query_text,
            ));
        }

        let show_ref = self.show_dax_reference;
        if show_ref {
            egui::SidePanel::right("dax_ref_panel")
                .default_width(270.0)
                .min_width(200.0)
                .show_inside(ui, |ui| {
                    ui.strong("Referencia rápida DAX");
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("dax_ref_scroll")
                        .show(ui, |ui| {
                            let mut last_cat = "";
                            for &(cat, sig, desc) in DAX_REFERENCE {
                                if cat != last_cat {
                                    ui.add_space(4.0);
                                    ui.label(egui::RichText::new(cat).strong());
                                    last_cat = cat;
                                }
                                if ui.small_button(sig).on_hover_text(desc).clicked() {
                                    self.dax_query_text.push_str(sig);
                                }
                            }
                        });
                });
        }

        egui::ScrollArea::vertical()
            .id_salt("dax_editor_scroll")
            .max_height(150.0)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.dax_query_text)
                        .code_editor()
                        .desired_rows(6)
                        .desired_width(f32::INFINITY),
                );
            });
        ui.separator();

        match &self.dax_query_result {
            Some(Ok(tbl)) => {
                ui.weak(format!(
                    "Resultado: {} columnas, {} filas",
                    tbl.column_count(),
                    tbl.row_count()
                ));
                render_table_grid(ui, tbl, None, false);
            }
            Some(Err(e)) => {
                ui.colored_label(err_color(ui), format!("Error DAX: {e}"));
            }
            None => {
                ui.weak("Pulsa 'Ejecutar (Ctrl+Enter)' para evaluar la consulta DAX sobre el modelo actual.");
            }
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
                    let first_col = self.first_col_of(&tname);
                    self.dax_modal = Some(DaxModal {
                        kind: DaxKind::Measure,
                        target_table: tname.clone(),
                        formula: format!("Total {first_col} = SUM({tname}[{first_col}])"),
                        error: None,
                        editing_index: None,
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
                        editing_index: None,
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
                        editing_index: None,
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
                    } else if let Some(di) = self.dax_tables.iter().position(|t| t.name == tname) {
                        self.open_edit_dax_table(di);
                    } else {
                        self.status_error = Some(format!(
                            "No se encontró consulta ni fórmula editable para '{tname}'."
                        ));
                    }
                }
                ModelAction::RefreshQuery(tname) => {
                    if let Some(qi) = self.queries.iter().position(|q| q.name == tname) {
                        let refresh_err = self.queries.get_mut(qi).and_then(|q| {
                            q.refresh()
                                .err()
                                .map(|e| format!("Error al actualizar '{}': {e}", q.name))
                        });
                        self.apply_queries();
                        if let Some(e) = refresh_err {
                            self.status_error = Some(e);
                        }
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

    fn open_edit_measure(&mut self, idx: usize) {
        if let Some(m) = self.measures.get(idx).cloned() {
            self.dax_modal = Some(DaxModal {
                kind: DaxKind::Measure,
                target_table: m.table,
                formula: format!("{} = {}", m.name, m.expression),
                error: None,
                editing_index: Some(idx),
            });
        }
    }

    fn open_edit_dax_table(&mut self, idx: usize) {
        if let Some(t) = self.dax_tables.get(idx).cloned() {
            let formula = self
                .dax_table_formulas
                .get(&t.name)
                .cloned()
                .unwrap_or_else(|| format!("{} = {}", t.name, t.name));
            self.dax_modal = Some(DaxModal {
                kind: DaxKind::Table,
                target_table: t.name,
                formula,
                error: None,
                editing_index: Some(idx),
            });
        }
    }

    fn rename_field_references(&mut self, old_qref: &str, new_qref: &str) {
        rename_field_references_in_pages(&mut self.doc.pages, old_qref, new_qref);
    }

    fn show_dax_modal(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.dax_modal.take() else {
            return;
        };
        let mut keep_open = true;
        let is_edit = modal.editing_index.is_some();
        let title = match (modal.kind, is_edit) {
            (DaxKind::Measure, true) => format!("Editar medida DAX — {}", modal.target_table),
            (DaxKind::Measure, false) => format!("Nueva medida DAX — {}", modal.target_table),
            (DaxKind::Column, _) => format!("Nueva columna calculada DAX — {}", modal.target_table),
            (DaxKind::Table, true) => "Editar tabla calculada DAX".to_string(),
            (DaxKind::Table, false) => "Nueva tabla calculada DAX".to_string(),
        };

        let table_names: Vec<String> = self.loaded_tables.iter().map(|t| t.name.clone()).collect();
        egui::Window::new(title)
            .collapsible(false)
            .resizable(true)
            .default_size([560.0, 320.0])
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                if matches!(modal.kind, DaxKind::Measure) && !table_names.is_empty() {
                    egui::ComboBox::from_label("Tabla destino")
                        .selected_text(&modal.target_table)
                        .show_ui(ui, |ui| {
                            for tn in &table_names {
                                ui.selectable_value(&mut modal.target_table, tn.clone(), tn);
                            }
                        });
                }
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
                let ok_lbl = if is_edit { "Guardar cambios" } else { "Aplicar" };
                ui.horizontal(|ui| {
                    if ui.button(ok_lbl).clicked() {
                        match modal.kind {
                            DaxKind::Measure => match split_assignment(&modal.formula) {
                                Ok((name, expr_src)) => match parse_dax(&expr_src) {
                                    Ok(_) => {
                                        if let Some(idx) = modal.editing_index {
                                            if let Some(existing) = self.measures.get_mut(idx) {
                                                let old_qref = format!("{}.{}", existing.table, existing.name);
                                                let new_qref = format!("{}.{}", modal.target_table, name);
                                                existing.table = modal.target_table.clone();
                                                existing.name = name;
                                                existing.expression = expr_src;
                                                if old_qref != new_qref {
                                                    self.rename_field_references(&old_qref, &new_qref);
                                                }
                                            }
                                        } else {
                                            self.measures.push(Measure {
                                                table: modal.target_table.clone(),
                                                name,
                                                expression: expr_src,
                                            });
                                        }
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
                                        "Esta tabla no tiene datos cargados en memoria (importa un archivo o BD primero).".into(),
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
                                        let new_name = new_table.name.clone();
                                        if let Some(idx) = modal.editing_index {
                                            if let Some(slot) = self.dax_tables.get_mut(idx) {
                                                let old_name = slot.name.clone();
                                                self.dax_table_formulas.remove(&old_name);
                                                *slot = new_table;
                                                self.dax_table_formulas
                                                    .insert(new_name, modal.formula.clone());
                                            }
                                        } else {
                                            self.dax_table_formulas
                                                .insert(new_name, modal.formula.clone());
                                            self.dax_tables.push(new_table);
                                        }
                                        self.apply_queries();
                                        if modal.editing_index.is_none()
                                            && !self.loaded_tables.is_empty()
                                        {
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

fn rename_field_references_in_pages(pages: &mut [ReportPage], old_qref: &str, new_qref: &str) {
    for p in pages {
        for v in &mut p.visuals {
            if v.bindings.x_axis.as_deref() == Some(old_qref) {
                v.bindings.x_axis = Some(new_qref.to_string());
            }
            if v.bindings.legend.as_deref() == Some(old_qref) {
                v.bindings.legend = Some(new_qref.to_string());
            }
            for (f, _) in &mut v.bindings.y_axis {
                if f == old_qref {
                    *f = new_qref.to_string();
                }
            }
            for f in &mut v.bindings.rows {
                if f == old_qref {
                    *f = new_qref.to_string();
                }
            }
            for f in &mut v.bindings.columns {
                if f == old_qref {
                    *f = new_qref.to_string();
                }
            }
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
                    ui.menu_button("+ Asignar", |ui| {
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
                    ui.menu_button("+ Agregar", |ui| {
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

fn resolve_canonical_table_col(
    queries: &[Query],
    loaded_tables: &[Table],
    tname: &str,
    col: &str,
) -> Option<(String, String)> {
    if let Some(q) = queries.iter().find(|q| q.name.eq_ignore_ascii_case(tname)) {
        if let Some(c) = q.base.columns.iter().find(|c| c.name.eq_ignore_ascii_case(col)) {
            return Some((q.name.clone(), c.name.clone()));
        }
    }
    if let Some(t) = loaded_tables
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case(tname))
    {
        if let Some(c) = t.columns.iter().find(|c| c.name.eq_ignore_ascii_case(col)) {
            return Some((t.name.clone(), c.name.clone()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::value::DataType;

    #[test]
    fn canonicalizes_case_mismatched_fk_names() {
        let pedidos = Table::new(
            "Pedidos",
            vec![Column::new("IdCliente", DataType::Integer, vec![])],
        );
        let clientes = Table::new(
            "Clientes",
            vec![Column::new("IdCliente", DataType::Integer, vec![])],
        );
        let queries = vec![
            Query::new(
                "Pedidos",
                SourceSpec::Manual {
                    text: String::new(),
                },
                pedidos,
                vec![],
            ),
            Query::new(
                "Clientes",
                SourceSpec::Manual {
                    text: String::new(),
                },
                clientes,
                vec![],
            ),
        ];

        assert_eq!(
            resolve_canonical_table_col(&queries, &[], "pedidos", "idcliente"),
            Some(("Pedidos".into(), "IdCliente".into()))
        );
        assert_eq!(
            resolve_canonical_table_col(&queries, &[], "clientes", "idcliente"),
            Some(("Clientes".into(), "IdCliente".into()))
        );
        assert_eq!(
            resolve_canonical_table_col(&queries, &[], "pedidos", "no_existe"),
            None
        );
    }

    #[test]
    fn renaming_measure_updates_visual_bindings() {
        let mut pages = vec![ReportPage {
            name: "p1".into(),
            display_name: "Página 1".into(),
            width: 1280.0,
            height: 720.0,
            visuals: vec![VisualContainer {
                id: "v1".into(),
                x: 0.0,
                y: 0.0,
                width: 300.0,
                height: 200.0,
                visual_type: "clusteredColumnChart".into(),
                title: None,
                fields: vec![],
                bindings: VisualBindings {
                    x_axis: Some("Categorias.Nombre".into()),
                    y_axis: vec![("Detalles.Total Ventas".into(), AggFunc::Sum)],
                    legend: Some("Detalles.Total Ventas".into()),
                    rows: vec!["Detalles.Total Ventas".into()],
                    columns: vec!["Detalles.Total Ventas".into()],
                },
                format: Default::default(),
            }],
        }];
        rename_field_references_in_pages(
            &mut pages,
            "Detalles.Total Ventas",
            "Pedidos.Ventas Netas",
        );
        let b = &pages[0].visuals[0].bindings;
        assert_eq!(b.x_axis.as_deref(), Some("Categorias.Nombre"));
        assert_eq!(b.y_axis[0].0, "Pedidos.Ventas Netas");
        assert_eq!(b.legend.as_deref(), Some("Pedidos.Ventas Netas"));
        assert_eq!(b.rows, vec!["Pedidos.Ventas Netas"]);
        assert_eq!(b.columns, vec!["Pedidos.Ventas Netas"]);
    }

    #[test]
    fn dirty_state_tracks_unsaved_edits_and_resets_on_clean() {
        let mut app = PowerDataApp::new();
        assert!(!app.is_dirty());

        app.doc.pages[0].display_name = "Resumen Editado".into();
        assert!(app.is_dirty());

        app.mark_clean();
        assert!(!app.is_dirty());

        app.measures.push(Measure {
            table: "Ventas".into(),
            name: "Total".into(),
            expression: "SUM(Ventas[Monto])".into(),
        });
        assert!(app.is_dirty());

        app.mark_clean();
        assert!(!app.is_dirty());

        app.model_state.relationships.push(Relationship {
            from_table: "Ventas".into(),
            from_col: "IdProd".into(),
            to_table: "Productos".into(),
            to_col: "IdProd".into(),
            cardinality: Cardinality::ManyToOne,
        });
        assert!(app.is_dirty());

        app.mark_clean();
        assert!(!app.is_dirty());
    }
}
