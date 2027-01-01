//! Non-blocking Database Import dialog (Navigator + Custom Read-Only SQL).

use crate::data::db::{
    self, profiles, CatalogKind, CatalogObject, DbConnectionProfile, DbCredentials, DbEngine,
    DbLoadResult, DbQueryMode, DbSecret, SqlServerAuth, TlsMode, DEFAULT_ROW_LIMIT,
};
use crate::data::import::SourceSpec;
use crate::data::query::Query;
use crate::ui::import_dialog::ImportResult;
use crate::ui::table_grid::render_table_grid;
use eframe::egui;
use std::sync::mpsc::{self, Receiver};

const PREVIEW_ROWS: usize = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExplorerTab {
    Tables,
    CustomSql,
}

enum DbTaskOutput {
    Test(Result<String, String>),
    ListObjects(Result<Vec<CatalogObject>, String>),
    PreviewTable(Result<DbLoadResult, String>),
    PreviewSql(Result<DbLoadResult, String>),
    Load(Result<ImportResult, String>),
}

pub struct DbDialog {
    saved_profiles: Vec<DbConnectionProfile>,
    selected_profile_idx: Option<usize>,
    profile: DbConnectionProfile,
    password_input: String,
    token_input: String,
    show_conn_string: bool,
    conn_string_input: String,

    status_ok: Option<String>,
    status_warn: Option<String>,
    status_err: Option<String>,

    pending: Option<(&'static str, Receiver<DbTaskOutput>)>,

    connected: bool,
    tab: ExplorerTab,
    objects: Vec<CatalogObject>,
    checked: Vec<bool>,
    focused: Option<usize>,
    filter: String,
    preview: Option<DbLoadResult>,
    preview_label: String,

    sql_name: String,
    sql_text: String,
    sql_preview: Option<DbLoadResult>,

    row_limit: usize,
    no_row_limit: bool,
    import_fks: bool,
}

impl DbDialog {
    pub fn new() -> Self {
        let saved_profiles = profiles::load_profiles();
        Self {
            saved_profiles,
            selected_profile_idx: None,
            profile: DbConnectionProfile::default(),
            password_input: String::new(),
            token_input: String::new(),
            show_conn_string: false,
            conn_string_input: String::new(),
            status_ok: None,
            status_warn: None,
            status_err: None,
            pending: None,
            connected: false,
            tab: ExplorerTab::Tables,
            objects: Vec::new(),
            checked: Vec::new(),
            focused: None,
            filter: String::new(),
            preview: None,
            preview_label: String::new(),
            sql_name: "ConsultaSQL".into(),
            sql_text: "SELECT * FROM ".into(),
            sql_preview: None,
            row_limit: DEFAULT_ROW_LIMIT,
            no_row_limit: false,
            import_fks: true,
        }
    }

    fn effective_row_limit(&self) -> Option<usize> {
        if self.no_row_limit {
            None
        } else {
            Some(self.row_limit.max(1))
        }
    }

    fn current_secret(&self) -> DbSecret {
        let pw = if self.profile.engine == DbEngine::Sqlite
            || (self.profile.engine == DbEngine::SqlServer
                && self.profile.mssql_auth != SqlServerAuth::SqlLogin)
        {
            None
        } else {
            Some(self.password_input.clone())
        };
        let tok = if self.profile.engine == DbEngine::SqlServer
            && self.profile.mssql_auth == SqlServerAuth::EntraToken
        {
            Some(self.token_input.clone())
        } else {
            None
        };
        DbSecret::new(pw, tok)
    }

    fn build_credentials(&self) -> DbCredentials {
        DbCredentials {
            profile: self.profile.clone(),
            secret: self.current_secret(),
            row_limit: self.effective_row_limit(),
        }
    }

    fn clear_connection_state(&mut self) {
        self.connected = false;
        self.objects.clear();
        self.checked.clear();
        self.focused = None;
        self.preview = None;
        self.preview_label.clear();
        self.sql_preview = None;
    }

    fn start_task<F>(&mut self, label: &'static str, work: F)
    where
        F: FnOnce() -> DbTaskOutput + Send + 'static,
    {
        self.status_err = None;
        self.status_ok = None;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
        self.pending = Some((label, rx));
    }

    fn poll_pending(&mut self, ctx: &egui::Context) -> Option<ImportResult> {
        let mut completed = None;
        if let Some((_, rx)) = &self.pending {
            match rx.try_recv() {
                Ok(out) => completed = Some(out),
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint();
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status_err = Some("La tarea en segundo plano se interrumpió.".into());
                    self.pending = None;
                }
            }
        }
        let output = completed?;
        self.pending = None;
        match output {
            DbTaskOutput::Test(Ok(msg)) => self.status_ok = Some(msg),
            DbTaskOutput::Test(Err(e)) => self.status_err = Some(e),
            DbTaskOutput::ListObjects(Ok(objs)) => {
                let n = objs.len();
                self.checked = vec![false; n];
                self.focused = None;
                self.preview = None;
                self.preview_label.clear();
                self.objects = objs;
                self.connected = true;
                self.status_ok = Some(format!("Conectado — {n} tablas/vistas disponibles."));
            }
            DbTaskOutput::ListObjects(Err(e)) => {
                self.connected = false;
                self.status_err = Some(e);
            }
            DbTaskOutput::PreviewTable(Ok(res)) => self.preview = Some(res),
            DbTaskOutput::PreviewTable(Err(e)) => {
                self.preview = None;
                self.status_err = Some(e);
            }
            DbTaskOutput::PreviewSql(Ok(res)) => {
                let rows = res.table.row_count();
                self.sql_preview = Some(res);
                self.status_ok = Some(format!("Vista previa: {rows} filas."));
            }
            DbTaskOutput::PreviewSql(Err(e)) => {
                self.sql_preview = None;
                self.status_err = Some(e);
            }
            DbTaskOutput::Load(Ok(res)) => return Some(res),
            DbTaskOutput::Load(Err(e)) => self.status_err = Some(e),
        }
        None
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<Option<ImportResult>> {
        if let Some(res) = self.poll_pending(ctx) {
            return Some(Some(res));
        }

        let mut outcome: Option<Option<ImportResult>> = None;
        let busy = self.pending.is_some();

        egui::Window::new("Conectar a base de datos (SQL)")
            .collapsible(false)
            .resizable(true)
            .default_size([920.0, 650.0])
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                self.render_header(ui, busy);
                ui.separator();
                self.render_connection_form(ui, busy);
                self.render_status_banners(ui);

                if self.connected {
                    ui.separator();
                    let explorer_h = (ui.available_height() - 46.0).max(200.0);
                    ui.allocate_ui(egui::vec2(ui.available_width(), explorer_h), |ui| {
                        self.render_explorer(ui, busy);
                    });
                }

                ui.separator();
                outcome = self.render_footer(ui, busy);
            });

        outcome
    }

    fn render_header(&mut self, ui: &mut egui::Ui, busy: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Motor:").strong());
            let prev_engine = self.profile.engine;
            egui::ComboBox::from_id_salt("db_engine")
                .selected_text(self.profile.engine.label())
                .show_ui(ui, |ui| {
                    for eng in DbEngine::ALL {
                        ui.add_enabled_ui(!busy, |ui| {
                            ui.selectable_value(&mut self.profile.engine, eng, eng.label());
                        });
                    }
                });
            if self.profile.engine != prev_engine {
                if self.profile.port == 0 || self.profile.port == prev_engine.default_port() {
                    self.profile.port = self.profile.engine.default_port();
                }
                self.profile.tls = self.profile.engine.default_tls();
                self.clear_connection_state();
                self.status_ok = None;
                self.status_err = None;
            }

            ui.add_space(12.0);
            ui.label(egui::RichText::new("Perfil:").strong());
            let selected_label = self
                .selected_profile_idx
                .and_then(|i| self.saved_profiles.get(i))
                .map(|p| p.name.as_str())
                .unwrap_or("(Sin seleccionar)");
            let mut pick_idx: Option<usize> = None;
            egui::ComboBox::from_id_salt("db_saved_profiles")
                .selected_text(selected_label)
                .width(190.0)
                .show_ui(ui, |ui| {
                    for (i, p) in self.saved_profiles.iter().enumerate() {
                        let label = format!("{} ({})", p.name, p.engine.label());
                        if ui
                            .selectable_label(self.selected_profile_idx == Some(i), label)
                            .clicked()
                        {
                            pick_idx = Some(i);
                        }
                    }
                });
            if let Some(i) = pick_idx {
                self.apply_saved_profile(i);
            }

            if ui
                .add_enabled(!busy, egui::Button::new("Guardar perfil"))
                .clicked()
            {
                self.save_current_profile();
            }
            if ui
                .add_enabled(
                    !busy && self.selected_profile_idx.is_some(),
                    egui::Button::new("Eliminar"),
                )
                .clicked()
            {
                self.delete_selected_profile();
            }

            ui.add_space(8.0);
            if ui
                .selectable_label(self.show_conn_string, "Pegar cadena de conexión")
                .clicked()
            {
                self.show_conn_string = !self.show_conn_string;
            }
        });

        if self.show_conn_string {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.conn_string_input)
                        .password(true)
                        .hint_text("postgresql://... | mysql://... | Server=tcp:...;Database=...;")
                        .desired_width((ui.available_width() - 95.0).max(200.0)),
                );
                if ui
                    .add_enabled(
                        !busy && !self.conn_string_input.trim().is_empty(),
                        egui::Button::new("Aplicar"),
                    )
                    .clicked()
                {
                    let raw = std::mem::take(&mut self.conn_string_input);
                    match db::parse_connection_string(&raw) {
                        Ok((parsed, secret)) => {
                            let existing_id = self.profile.id.clone();
                            let existing_name = self.profile.name.clone();
                            self.profile = parsed;
                            self.profile.id = existing_id;
                            self.profile.name = existing_name;
                            self.password_input = secret.password().unwrap_or("").to_string();
                            self.token_input = secret.entra_token().unwrap_or("").to_string();
                            self.clear_connection_state();
                            self.show_conn_string = false;
                            self.status_err = None;
                            self.status_ok = Some(
                                "Cadena aplicada (entrada limpiada por seguridad).".into(),
                            );
                        }
                        Err(e) => self.status_err = Some(e),
                    }
                }
            });
        }
    }

    fn apply_saved_profile(&mut self, idx: usize) {
        let Some(p) = self.saved_profiles.get(idx).cloned() else {
            return;
        };
        self.selected_profile_idx = Some(idx);
        match profiles::load_secret(&p.id) {
            Ok(secret) => {
                self.password_input = secret.password().unwrap_or("").to_string();
                self.token_input = secret.entra_token().unwrap_or("").to_string();
                self.status_warn = None;
                self.status_err = None;
            }
            Err(e) => {
                self.password_input.clear();
                self.token_input.clear();
                self.status_warn = Some(format!(
                    "No se pudo leer la credencial del llavero: {e}"
                ));
            }
        }
        self.profile = p;
        self.clear_connection_state();
    }

    fn save_current_profile(&mut self) {
        if self.profile.id.is_empty() {
            self.profile.id = profiles::new_profile_id();
        }
        if self.profile.name.trim().is_empty() {
            self.profile.name = if self.profile.engine.is_file_based() {
                self.profile
                    .sqlite_path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "SQLite".into())
            } else if self.profile.database.trim().is_empty() {
                format!("{} — {}", self.profile.engine.label(), self.profile.host)
            } else {
                format!("{}/{}", self.profile.host, self.profile.database)
            };
        }
        let secret = self.current_secret();
        match profiles::save_profile(&self.profile, &secret) {
            Ok(warn) => {
                self.saved_profiles = profiles::load_profiles();
                self.selected_profile_idx = self
                    .saved_profiles
                    .iter()
                    .position(|p| p.id == self.profile.id);
                self.status_warn = warn;
                self.status_err = None;
                self.status_ok = Some(format!("Perfil '{}' guardado.", self.profile.name));
            }
            Err(e) => self.status_err = Some(e),
        }
    }

    fn delete_selected_profile(&mut self) {
        let Some(idx) = self.selected_profile_idx else {
            return;
        };
        let Some(p) = self.saved_profiles.get(idx).cloned() else {
            return;
        };
        match profiles::delete_profile(&p.id) {
            Ok(()) => {
                self.saved_profiles = profiles::load_profiles();
                self.selected_profile_idx = None;
                self.profile.id.clear();
                self.status_ok = Some(format!("Perfil '{}' eliminado.", p.name));
            }
            Err(e) => self.status_err = Some(e),
        }
    }

    fn render_connection_form(&mut self, ui: &mut egui::Ui, busy: bool) {
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal(|ui| {
                ui.label("Nombre perfil:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.profile.name)
                        .hint_text("Opcional, ej. Producción Azure SQL")
                        .desired_width(240.0),
                );
            });

            if self.profile.engine.is_file_based() {
                ui.horizontal(|ui| {
                    ui.label("Archivo SQLite:");
                    let mut path_str = self.profile.sqlite_path.to_string_lossy().into_owned();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut path_str)
                                .desired_width((ui.available_width() - 120.0).max(200.0)),
                        )
                        .changed()
                    {
                        self.profile.sqlite_path = path_str.into();
                        self.clear_connection_state();
                    }
                    if ui.button("Examinar...").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("SQLite", &["db", "sqlite", "sqlite3", "s3db"])
                            .pick_file()
                        {
                            self.profile.sqlite_path = p;
                            self.clear_connection_state();
                        }
                    }
                });
                ui.weak("El archivo se abre en modo solo lectura (SQLITE_OPEN_READ_ONLY).");
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Host:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.profile.host)
                            .hint_text("servidor.database.windows.net")
                            .desired_width(240.0),
                    );
                    ui.label("Puerto:");
                    let mut port_i32 = i32::from(self.profile.port);
                    if ui
                        .add(egui::DragValue::new(&mut port_i32).range(1..=65535))
                        .changed()
                    {
                        self.profile.port = port_i32 as u16;
                    }
                    ui.label("Base de datos:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.profile.database)
                            .desired_width(180.0),
                    );
                });

                ui.horizontal_wrapped(|ui| {
                    ui.label("TLS:");
                    egui::ComboBox::from_id_salt("db_tls")
                        .selected_text(self.profile.tls.label())
                        .show_ui(ui, |ui| {
                            for mode in TlsMode::ALL {
                                ui.selectable_value(&mut self.profile.tls, mode, mode.label());
                            }
                        });
                    if self.profile.engine == DbEngine::SqlServer {
                        ui.add_space(8.0);
                        ui.label("Autenticación:");
                        egui::ComboBox::from_id_salt("db_mssql_auth")
                            .selected_text(self.profile.mssql_auth.label())
                            .show_ui(ui, |ui| {
                                for auth in SqlServerAuth::ALL {
                                    ui.selectable_value(
                                        &mut self.profile.mssql_auth,
                                        auth,
                                        auth.label(),
                                    );
                                }
                            });
                    }
                });

                if self.profile.tls.is_insecure() {
                    ui.colored_label(
                        egui::Color32::from_rgb(217, 119, 6),
                        "Advertencia: la validación de certificado TLS está relajada o desactivada. Úsalo solo en desarrollo local.",
                    );
                }

                match (self.profile.engine, self.profile.mssql_auth) {
                    (DbEngine::SqlServer, SqlServerAuth::EntraDeveloperTools) => {
                        ui.weak(
                            "Sin contraseñas: usa tu sesión activa de Azure CLI (`az login`) o Azure Developer CLI (`azd auth login`).",
                        );
                    }
                    (DbEngine::SqlServer, SqlServerAuth::EntraToken) => {
                        ui.horizontal(|ui| {
                            ui.label("Token Entra ID:");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.token_input)
                                    .password(true)
                                    .hint_text("Token JWT de vida corta (scope database.windows.net)")
                                    .desired_width(420.0),
                            );
                        });
                    }
                    _ => {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Usuario:");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.profile.username)
                                    .desired_width(180.0),
                            );
                            ui.label("Contraseña:");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.password_input)
                                    .password(true)
                                    .desired_width(220.0),
                            );
                        });
                    }
                }
            }

            ui.horizontal(|ui| {
                if ui.button("Probar conexión").clicked() {
                    let creds = self.build_credentials();
                    self.start_task("Probando conexión...", move || {
                        DbTaskOutput::Test(db::test_connection(&creds))
                    });
                }
                if ui.button("Conectar").clicked() {
                    let creds = self.build_credentials();
                    self.start_task("Conectando y leyendo esquema...", move || {
                        DbTaskOutput::ListObjects(db::list_objects(&creds))
                    });
                }
            });
        });
    }

    fn render_status_banners(&self, ui: &mut egui::Ui) {
        if let Some((label, _)) = &self.pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(*label);
            });
        }
        if let Some(err) = &self.status_err {
            let color = if ui.visuals().dark_mode {
                egui::Color32::LIGHT_RED
            } else {
                egui::Color32::from_rgb(185, 28, 28)
            };
            ui.colored_label(color, format!("Error: {err}"));
        } else if let Some(ok) = &self.status_ok {
            let color = if ui.visuals().dark_mode {
                egui::Color32::from_rgb(134, 239, 172)
            } else {
                egui::Color32::from_rgb(21, 128, 61)
            };
            ui.colored_label(color, ok.as_str());
        }
        if let Some(warn) = &self.status_warn {
            ui.colored_label(egui::Color32::from_rgb(217, 119, 6), format!("Aviso: {warn}"));
        }
    }

    fn render_explorer(&mut self, ui: &mut egui::Ui, busy: bool) {
        ui.horizontal(|ui| {
            ui.selectable_value(
                &mut self.tab,
                ExplorerTab::Tables,
                "Tablas y vistas",
            );
            ui.selectable_value(
                &mut self.tab,
                ExplorerTab::CustomSql,
                "Consulta SQL personalizada",
            );
        });
        ui.separator();

        match self.tab {
            ExplorerTab::Tables => self.render_tables_tab(ui, busy),
            ExplorerTab::CustomSql => self.render_sql_tab(ui, busy),
        }
    }

    fn render_tables_tab(&mut self, ui: &mut egui::Ui, busy: bool) {
        let mut preview_idx: Option<usize> = None;
        let filter_lower = self.filter.trim().to_ascii_lowercase();
        let body_h = (ui.available_height() - 36.0).max(150.0);

        ui.allocate_ui(egui::vec2(ui.available_width(), body_h), |ui| {
            ui.columns(2, |cols| {
                cols[0].horizontal(|ui| {
                    ui.label("Filtrar:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.filter)
                            .hint_text("esquema.tabla")
                            .desired_width(ui.available_width()),
                    );
                });
                cols[0].separator();
                egui::ScrollArea::vertical()
                    .id_salt("db_objects_list")
                    .show(&mut cols[0], |ui| {
                        if self.objects.is_empty() {
                            ui.weak("No se encontraron tablas ni vistas.");
                            return;
                        }
                        for (i, obj) in self.objects.iter().enumerate() {
                            let display = obj.display_name();
                            if !filter_lower.is_empty()
                                && !display.to_ascii_lowercase().contains(&filter_lower)
                            {
                                continue;
                            }
                            let icon = match obj.kind {
                                CatalogKind::Table => "[T]",
                                CatalogKind::View => "[V]",
                            };
                            ui.horizontal(|ui| {
                                ui.add_enabled(!busy, egui::Checkbox::without_text(&mut self.checked[i]));
                                if ui
                                    .add_enabled(
                                        !busy,
                                        egui::SelectableLabel::new(
                                            self.focused == Some(i),
                                            format!("{icon} {display}"),
                                        ),
                                    )
                                    .clicked()
                                {
                                    preview_idx = Some(i);
                                }
                            });
                        }
                    });

                let heading = if self.preview_label.is_empty() {
                    "Vista previa (selecciona una tabla o vista)".to_string()
                } else {
                    format!("Vista previa: {}", self.preview_label)
                };
                cols[1].label(egui::RichText::new(heading).strong());
                cols[1].separator();
                if let Some(res) = &self.preview {
                    if res.truncated {
                        cols[1].weak(format!("Mostrando las primeras {} filas.", res.table.row_count()));
                    }
                    render_table_grid(&mut cols[1], &res.table, None, false);
                } else {
                    cols[1].weak("Haz clic en un objeto de la izquierda para previsualizar hasta 30 filas.");
                }
            });
        });

        if let Some(i) = preview_idx {
            let obj = self.objects[i].clone();
            self.focused = Some(i);
            self.preview_label = obj.display_name();
            let creds = self.build_credentials();
            self.start_task("Cargando vista previa...", move || {
                DbTaskOutput::PreviewTable(db::preview_object(&creds, &obj, PREVIEW_ROWS))
            });
        }

        ui.separator();
        ui.horizontal_wrapped(|ui| {
            self.render_row_limit_controls(ui, busy);
            ui.add_space(16.0);
            ui.add_enabled(
                !busy,
                egui::Checkbox::new(
                    &mut self.import_fks,
                    "Importar relaciones (claves foráneas)",
                ),
            );
        });
    }

    fn render_sql_tab(&mut self, ui: &mut egui::Ui, busy: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Nombre de tabla:");
            ui.add(egui::TextEdit::singleline(&mut self.sql_name).desired_width(180.0));
            ui.add_space(8.0);
            ui.weak("Modo solo lectura (solo SELECT / WITH, sin sentencias múltiples)");
        });

        ui.add_enabled_ui(!busy, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("db_sql_editor")
                .max_height(110.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.sql_text)
                            .code_editor()
                            .desired_rows(5)
                            .desired_width(f32::INFINITY),
                    );
                });
        });

        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !busy && !self.sql_text.trim().is_empty(),
                    egui::Button::new("Vista previa (30 filas)"),
                )
                .clicked()
            {
                let creds = self.build_credentials();
                let name = self.sql_name.trim().to_string();
                let sql = self.sql_text.clone();
                self.start_task("Ejecutando vista previa SQL...", move || {
                    DbTaskOutput::PreviewSql(db::run_custom_sql(&creds, &name, &sql, Some(PREVIEW_ROWS)))
                });
            }
            self.render_row_limit_controls(ui, busy);
        });

        ui.separator();
        let grid_h = (ui.available_height() - 8.0).max(110.0);
        ui.allocate_ui(egui::vec2(ui.available_width(), grid_h), |ui| {
            if let Some(res) = &self.sql_preview {
                if res.truncated {
                    ui.weak(format!("Mostrando las primeras {} filas.", res.table.row_count()));
                }
                render_table_grid(ui, &res.table, None, false);
            } else {
                ui.weak("Ejecuta una vista previa para inspeccionar el resultado.");
            }
        });
    }

    fn render_row_limit_controls(&mut self, ui: &mut egui::Ui, busy: bool) {
        ui.add_enabled_ui(!busy, |ui| {
            ui.label("Límite de filas:");
            ui.add_enabled(
                !self.no_row_limit,
                egui::DragValue::new(&mut self.row_limit)
                    .range(1..=10_000_000)
                    .speed(1000),
            );
            ui.checkbox(&mut self.no_row_limit, "Sin límite");
        });
    }

    fn render_footer(&mut self, ui: &mut egui::Ui, busy: bool) -> Option<Option<ImportResult>> {
        let mut outcome = None;
        let can_load = self.connected
            && !busy
            && match self.tab {
                ExplorerTab::Tables => self.checked.iter().any(|&c| c),
                ExplorerTab::CustomSql => {
                    !self.sql_name.trim().is_empty() && !self.sql_text.trim().is_empty()
                }
            };

        ui.horizontal(|ui| {
            if ui
                .add_enabled(can_load, egui::Button::new("Cargar"))
                .clicked()
            {
                self.start_load(false);
            }
            if ui
                .add_enabled(can_load, egui::Button::new("Transformar datos"))
                .clicked()
            {
                self.start_load(true);
            }
            if ui.button("Cancelar").clicked() {
                outcome = Some(None);
            }
        });

        outcome
    }

    fn start_load(&mut self, open_editor: bool) {
        let creds = self.build_credentials();
        let row_limit = self.effective_row_limit();
        match self.tab {
            ExplorerTab::Tables => {
                let selected: Vec<CatalogObject> = self
                    .objects
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| self.checked[*i])
                    .map(|(_, o)| o.clone())
                    .collect();
                let import_fks = self.import_fks && !selected.is_empty();
                self.start_task("Importando tablas desde base de datos...", move || {
                    let mut queries = Vec::with_capacity(selected.len());
                    for obj in &selected {
                        match db::load_object(&creds, obj, row_limit) {
                            Ok(res) => {
                                let source = SourceSpec::Database {
                                    credentials: creds.clone(),
                                    query: DbQueryMode::Table {
                                        schema: obj.schema.clone(),
                                        name: obj.name.clone(),
                                    },
                                };
                                queries.push(Query::new(
                                    obj.default_table_name(),
                                    source,
                                    res.table,
                                    Vec::new(),
                                ));
                            }
                            Err(e) => {
                                return DbTaskOutput::Load(Err(format!(
                                    "Error cargando {}: {e}",
                                    obj.display_name()
                                )));
                            }
                        }
                    }
                    let (relationships, warning) = if import_fks {
                        match db::list_foreign_keys(&creds, &selected) {
                            Ok(rels) => (rels, None),
                            Err(e) => (
                                Vec::new(),
                                Some(format!("No se pudieron importar relaciones (FK): {e}")),
                            ),
                        }
                    } else {
                        (Vec::new(), None)
                    };
                    DbTaskOutput::Load(Ok(ImportResult {
                        queries,
                        relationships,
                        open_editor,
                        warning,
                    }))
                });
            }
            ExplorerTab::CustomSql => {
                let name = self.sql_name.trim().to_string();
                let sql = self.sql_text.clone();
                self.start_task("Ejecutando consulta SQL...", move || {
                    match db::run_custom_sql(&creds, &name, &sql, row_limit) {
                        Ok(res) => {
                            let source = SourceSpec::Database {
                                credentials: creds.clone(),
                                query: DbQueryMode::CustomSql {
                                    name: name.clone(),
                                    sql,
                                },
                            };
                            let q = Query::new(name, source, res.table, Vec::new());
                            DbTaskOutput::Load(Ok(ImportResult {
                                queries: vec![q],
                                relationships: Vec::new(),
                                open_editor,
                                warning: None,
                            }))
                        }
                        Err(e) => DbTaskOutput::Load(Err(e)),
                    }
                });
            }
        }
    }
}
