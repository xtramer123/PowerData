//! Import dialogs: CSV/Text preview, Excel Navigator, and Manual Data Entry.

use crate::data::import::{
    csv_from_bytes, excel_sheet_names, file_stem, load_csv, load_excel_sheet, parse_pasted_text,
    CsvOptions, Delimiter, SourceSpec, TextEncoding,
};
use crate::data::query::Query;
use crate::data::table::{Relationship, Table};
use crate::data::transform::{initial_steps, looks_like_header_row};
use crate::ui::db_dialog::DbDialog;
use crate::ui::table_grid::render_table_grid;
use eframe::egui;
use std::path::PathBuf;

pub struct ImportResult {
    pub queries: Vec<Query>,
    pub relationships: Vec<Relationship>,
    pub open_editor: bool,
    pub warning: Option<String>,
}

pub enum ImportDialog {
    Csv(CsvDialog),
    Excel(ExcelDialog),
    Manual(ManualDialog),
    Database(Box<DbDialog>),
}

pub struct CsvDialog {
    path: PathBuf,
    raw_bytes: Vec<u8>,
    options: CsvOptions,
    promote_headers: bool,
    preview: Result<Table, String>,
}

pub struct ExcelDialog {
    path: PathBuf,
    sheets: Vec<String>,
    checked: Vec<bool>,
    focused: usize,
    preview: Result<Table, String>,
}

pub struct ManualDialog {
    name: String,
    text: String,
    promote_headers: bool,
}

impl ImportDialog {
    pub fn open_csv(path: PathBuf) -> Result<Self, String> {
        let raw_bytes =
            std::fs::read(&path).map_err(|e| format!("No se pudo leer {}: {e}", path.display()))?;
        let options = CsvOptions::default();
        let preview = csv_from_bytes(&raw_bytes, &file_stem(&path), &options, Some(30));
        Ok(Self::Csv(CsvDialog {
            path,
            raw_bytes,
            options,
            promote_headers: true,
            preview,
        }))
    }

    pub fn open_excel(path: PathBuf) -> Result<Self, String> {
        let sheets = excel_sheet_names(&path)?;
        if sheets.is_empty() {
            return Err("El libro de Excel no contiene hojas.".into());
        }
        let mut checked = vec![false; sheets.len()];
        checked[0] = true;
        let preview = load_excel_sheet(&path, &sheets[0]).map(|t| t.head(30));
        Ok(Self::Excel(ExcelDialog {
            path,
            sheets,
            checked,
            focused: 0,
            preview,
        }))
    }

    pub fn open_manual() -> Self {
        Self::Manual(ManualDialog {
            name: "Tabla".to_string(),
            text: "Producto\tCategoría\tPrecio\nLaptop\tTecnología\t1200\nMouse\tAccesorios\t25.5\nMonitor\tTecnología\t340".to_string(),
            promote_headers: true,
        })
    }

    pub fn open_database() -> Self {
        Self::Database(Box::new(DbDialog::new()))
    }

    /// Renders the modal window. Returns `Some(None)` if cancelled, `Some(Some(res))` if loaded.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Option<ImportResult>> {
        match self {
            ImportDialog::Csv(d) => show_csv(ctx, d),
            ImportDialog::Excel(d) => show_excel(ctx, d),
            ImportDialog::Manual(d) => show_manual(ctx, d),
            ImportDialog::Database(d) => d.show(ctx),
        }
    }
}

fn show_csv(ctx: &egui::Context, d: &mut CsvDialog) -> Option<Option<ImportResult>> {
    let mut outcome: Option<Option<ImportResult>> = None;
    let file_name = d
        .path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    egui::Window::new(format!("Importar CSV — {file_name}"))
        .collapsible(false)
        .resizable(true)
        .default_size([780.0, 500.0])
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.screen_rect().center())
        .show(ctx, |ui| {
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.label("Origen del archivo:");
                egui::ComboBox::from_id_salt("csv_enc")
                    .selected_text(d.options.encoding.label())
                    .show_ui(ui, |ui| {
                        for enc in TextEncoding::ALL {
                            if ui
                                .selectable_value(&mut d.options.encoding, enc, enc.label())
                                .changed()
                            {
                                changed = true;
                            }
                        }
                    });

                ui.add_space(12.0);
                ui.label("Delimitador:");
                egui::ComboBox::from_id_salt("csv_delim")
                    .selected_text(d.options.delimiter.label())
                    .show_ui(ui, |ui| {
                        for del in Delimiter::ALL {
                            if ui
                                .selectable_value(&mut d.options.delimiter, del, del.label())
                                .changed()
                            {
                                changed = true;
                            }
                        }
                    });
            });

            ui.checkbox(
                &mut d.promote_headers,
                "Usar primera fila como encabezados y detectar tipos",
            );

            if changed {
                d.preview =
                    csv_from_bytes(&d.raw_bytes, &file_stem(&d.path), &d.options, Some(30));
            }

            ui.separator();
            ui.label(egui::RichText::new("Vista previa (primeras 30 filas):").strong());

            let grid_h = (ui.available_height() - 48.0).max(160.0);
            ui.allocate_ui(egui::vec2(ui.available_width(), grid_h), |ui| {
                match &d.preview {
                    Ok(table) => {
                        render_table_grid(ui, table, None, false);
                    }
                    Err(e) => {
                        ui.colored_label(if ui.visuals().dark_mode { egui::Color32::LIGHT_RED } else { egui::Color32::from_rgb(185, 28, 28) }, e);
                    }
                }
            });

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Cargar").clicked() {
                    if let Ok(base) = load_csv(&d.path, &d.options) {
                        let steps = initial_steps(&base, d.promote_headers);
                        let q = Query::new(
                            file_stem(&d.path),
                            SourceSpec::Csv {
                                path: d.path.clone(),
                                options: d.options,
                            },
                            base,
                            steps,
                        );
                        outcome = Some(Some(ImportResult {
                            queries: vec![q],
                            relationships: Vec::new(),
                            open_editor: false,
                            warning: None,
                        }));
                    }
                }
                if ui.button("Transformar datos").clicked() {
                    if let Ok(base) = load_csv(&d.path, &d.options) {
                        let steps = initial_steps(&base, d.promote_headers);
                        let q = Query::new(
                            file_stem(&d.path),
                            SourceSpec::Csv {
                                path: d.path.clone(),
                                options: d.options,
                            },
                            base,
                            steps,
                        );
                        outcome = Some(Some(ImportResult {
                            queries: vec![q],
                            relationships: Vec::new(),
                            open_editor: true,
                            warning: None,
                        }));
                    }
                }
                if ui.button("Cancelar").clicked() {
                    outcome = Some(None);
                }
            });
        });

    outcome
}

fn show_excel(ctx: &egui::Context, d: &mut ExcelDialog) -> Option<Option<ImportResult>> {
    let mut outcome: Option<Option<ImportResult>> = None;
    let file_name = d
        .path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    egui::Window::new(format!("Navegador de Excel — {file_name}"))
        .collapsible(false)
        .resizable(true)
        .default_size([820.0, 520.0])
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.screen_rect().center())
        .show(ctx, |ui| {
            let body_h = (ui.available_height() - 46.0).max(200.0);
            ui.allocate_ui(egui::vec2(ui.available_width(), body_h), |ui| {
                ui.columns(2, |cols| {
                    cols[0].label(egui::RichText::new("Hojas del libro:").strong());
                    cols[0].separator();
                    egui::ScrollArea::vertical()
                        .id_salt("excel_sheets")
                        .show(&mut cols[0], |ui| {
                            for (i, sheet) in d.sheets.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut d.checked[i], "");
                                    if ui
                                        .selectable_label(d.focused == i, sheet.as_str())
                                        .clicked()
                                    {
                                        d.focused = i;
                                        d.preview = load_excel_sheet(&d.path, sheet)
                                            .map(|t| t.head(30));
                                    }
                                });
                            }
                        });

                    let active_sheet = d.sheets.get(d.focused).map(String::as_str).unwrap_or("");
                    cols[1].label(
                        egui::RichText::new(format!("Vista previa: {active_sheet}")).strong(),
                    );
                    cols[1].separator();
                    match &d.preview {
                        Ok(table) => {
                            render_table_grid(&mut cols[1], table, None, false);
                        }
                        Err(e) => {
                            cols[1].colored_label(if cols[1].visuals().dark_mode { egui::Color32::LIGHT_RED } else { egui::Color32::from_rgb(185, 28, 28) }, e);
                        }
                    }
                });
            });

            ui.separator();
            let any_checked = d.checked.iter().any(|&c| c);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(any_checked, egui::Button::new("Cargar"))
                    .clicked()
                {
                    if let Ok(queries) = load_checked_sheets(d) {
                        outcome = Some(Some(ImportResult {
                            queries,
                            relationships: Vec::new(),
                            open_editor: false,
                            warning: None,
                        }));
                    }
                }
                if ui
                    .add_enabled(any_checked, egui::Button::new("Transformar datos"))
                    .clicked()
                {
                    if let Ok(queries) = load_checked_sheets(d) {
                        outcome = Some(Some(ImportResult {
                            queries,
                            relationships: Vec::new(),
                            open_editor: true,
                            warning: None,
                        }));
                    }
                }
                if ui.button("Cancelar").clicked() {
                    outcome = Some(None);
                }
            });
        });

    outcome
}

fn load_checked_sheets(d: &ExcelDialog) -> Result<Vec<Query>, String> {
    let mut out = Vec::new();
    for (i, sheet) in d.sheets.iter().enumerate() {
        if !d.checked[i] {
            continue;
        }
        let base = load_excel_sheet(&d.path, sheet)?;
        let promote = looks_like_header_row(&base);
        let steps = initial_steps(&base, promote);
        out.push(Query::new(
            sheet.clone(),
            SourceSpec::Excel {
                path: d.path.clone(),
                sheet: sheet.clone(),
            },
            base,
            steps,
        ));
    }
    Ok(out)
}

fn show_manual(ctx: &egui::Context, d: &mut ManualDialog) -> Option<Option<ImportResult>> {
    let mut outcome: Option<Option<ImportResult>> = None;

    egui::Window::new("Crear tabla (Especificar datos)")
        .collapsible(false)
        .resizable(true)
        .default_size([640.0, 420.0])
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.screen_rect().center())
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Nombre de la tabla:");
                ui.text_edit_singleline(&mut d.name);
            });
            ui.checkbox(
                &mut d.promote_headers,
                "Primera fila como encabezados",
            );
            ui.label("Pega datos desde Excel (tabulaciones) o CSV:");
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut d.text)
                            .code_editor()
                            .desired_rows(12)
                            .desired_width(f32::INFINITY),
                    );
                });

            ui.separator();
            ui.horizontal(|ui| {
                let valid = !d.name.trim().is_empty() && !d.text.trim().is_empty();
                if ui.add_enabled(valid, egui::Button::new("Cargar")).clicked() {
                    let tname = d.name.trim().to_string();
                    let base = parse_pasted_text(&d.text, &tname);
                    let steps = initial_steps(&base, d.promote_headers);
                    let q = Query::new(
                        tname,
                        SourceSpec::Manual {
                            text: d.text.clone(),
                        },
                        base,
                        steps,
                    );
                    outcome = Some(Some(ImportResult {
                        queries: vec![q],
                        relationships: Vec::new(),
                        open_editor: false,
                        warning: None,
                    }));
                }
                if ui
                    .add_enabled(valid, egui::Button::new("Transformar datos"))
                    .clicked()
                {
                    let tname = d.name.trim().to_string();
                    let base = parse_pasted_text(&d.text, &tname);
                    let steps = initial_steps(&base, d.promote_headers);
                    let q = Query::new(
                        tname,
                        SourceSpec::Manual {
                            text: d.text.clone(),
                        },
                        base,
                        steps,
                    );
                    outcome = Some(Some(ImportResult {
                        queries: vec![q],
                        relationships: Vec::new(),
                        open_editor: true,
                        warning: None,
                    }));
                }
                if ui.button("Cancelar").clicked() {
                    outcome = Some(None);
                }
            });
        });

    outcome
}
