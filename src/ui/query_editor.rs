//! Power Query Editor window/view: ribbon, queries list, formula bar,
//! virtualized data preview, and Applied Steps panel.

use crate::data::expr::function_names;
use crate::data::query::{Query, StepError};
use crate::data::table::Table;
use crate::data::transform::{AggOp, Aggregation, FilterOp, Step, TextOp};
use crate::ui::table_grid::{render_table_grid, GridAction};
use eframe::egui;

pub struct QueryEditor {
    pub queries: Vec<Query>,
    pub active_query: usize,
    /// Number of steps applied for preview (0 = Origen, steps.len() = all).
    pub applied_steps: usize,
    pub selected_col: Option<String>,
    cached_table: Result<Table, StepError>,
    modal: Option<EditorModal>,
}

enum EditorModal {
    Filter {
        column: String,
        op: FilterOp,
        value: String,
    },
    Replace {
        column: String,
        find: String,
        replace: String,
    },
    Split {
        column: String,
        delimiter: String,
    },
    Rename {
        from: String,
        to: String,
    },
    TopN {
        keep: bool,
        count: String,
    },
    CustomColumn {
        name: String,
        expression: String,
    },
    GroupBy {
        key_col: String,
        agg_name: String,
        agg_op: AggOp,
        agg_col: String,
    },
}

impl QueryEditor {
    pub fn new(queries: Vec<Query>, active_query: usize) -> Self {
        let active_query = active_query.min(queries.len().saturating_sub(1));
        let applied_steps = queries.get(active_query).map_or(0, |q| q.steps.len());
        let mut editor = Self {
            queries,
            active_query,
            applied_steps,
            selected_col: None,
            cached_table: Ok(Table::default()),
            modal: None,
        };
        editor.recompute();
        editor
    }

    fn recompute(&mut self) {
        if let Some(q) = self.queries.get(self.active_query) {
            self.applied_steps = self.applied_steps.min(q.steps.len());
            self.cached_table = q.evaluate(self.applied_steps);
        } else {
            self.cached_table = Ok(Table::default());
        }
    }

    fn push_step(&mut self, step: Step) {
        if let Some(q) = self.queries.get_mut(self.active_query) {
            // If user is previewing an earlier step, truncate future steps or append at applied_steps
            if self.applied_steps < q.steps.len() {
                q.steps.truncate(self.applied_steps);
            }
            q.steps.push(step);
            self.applied_steps = q.steps.len();
            self.recompute();
        }
    }

    fn selected_or_first_col(&self) -> Option<String> {
        if let Some(c) = &self.selected_col {
            return Some(c.clone());
        }
        if let Ok(t) = &self.cached_table {
            return t.columns.first().map(|c| c.name.clone());
        }
        None
    }

    /// Renders the editor. Returns `Some(true)` for Close & Apply, `Some(false)` for Discard.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<bool> {
        let mut close_result: Option<bool> = None;

        // Top Ribbon
        egui::TopBottomPanel::top("pq_ribbon")
            .exact_height(74.0)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .button(
                            egui::RichText::new("✔ Cerrar y aplicar")
                                .strong()
                                .color(egui::Color32::from_rgb(130, 220, 140)),
                        )
                        .clicked()
                    {
                        close_result = Some(true);
                    }
                    if ui.button("✖ Descartar").clicked() {
                        close_result = Some(false);
                    }
                    ui.separator();

                    if ui.button("🔄 Actualizar").clicked() {
                        if let Some(q) = self.queries.get_mut(self.active_query) {
                            let _ = q.refresh();
                            self.recompute();
                        }
                    }

                    ui.separator();
                    if ui.button("⬆ Usar 1ª fila como encabezado").clicked() {
                        self.push_step(Step::PromoteHeaders);
                    }
                    if ui.button("⬇ Degradar encabezados").clicked() {
                        self.push_step(Step::DemoteHeaders);
                    }

                    ui.separator();
                    ui.menu_button("🗑 Quitar filas", |ui| {
                        if ui.button("Quitar filas superiores...").clicked() {
                            self.modal = Some(EditorModal::TopN {
                                keep: false,
                                count: "1".into(),
                            });
                            ui.close_menu();
                        }
                        if ui.button("Conservar filas superiores...").clicked() {
                            self.modal = Some(EditorModal::TopN {
                                keep: true,
                                count: "10".into(),
                            });
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Quitar filas en blanco").clicked() {
                            self.push_step(Step::RemoveBlankRows);
                            ui.close_menu();
                        }
                        if ui.button("Quitar duplicados").clicked() {
                            let cols = self
                                .selected_col
                                .clone()
                                .map(|c| vec![c])
                                .unwrap_or_default();
                            self.push_step(Step::RemoveDuplicates(cols));
                            ui.close_menu();
                        }
                        if ui.button("Quitar errores").clicked() {
                            let cols = self
                                .selected_col
                                .clone()
                                .map(|c| vec![c])
                                .unwrap_or_default();
                            self.push_step(Step::RemoveErrors(cols));
                            ui.close_menu();
                        }
                    });
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let has_col = self.selected_or_first_col().is_some();

                    ui.add_enabled_ui(has_col, |ui| {
                        if ui.button("🔍 Filtrar").clicked() {
                            if let Some(col) = self.selected_or_first_col() {
                                self.modal = Some(EditorModal::Filter {
                                    column: col,
                                    op: FilterOp::Equals,
                                    value: String::new(),
                                });
                            }
                        }
                        if ui.button("✂ Dividir columna").clicked() {
                            if let Some(col) = self.selected_or_first_col() {
                                self.modal = Some(EditorModal::Split {
                                    column: col,
                                    delimiter: "-".into(),
                                });
                            }
                        }
                        if ui.button("🔁 Reemplazar valores").clicked() {
                            if let Some(col) = self.selected_or_first_col() {
                                self.modal = Some(EditorModal::Replace {
                                    column: col,
                                    find: String::new(),
                                    replace: String::new(),
                                });
                            }
                        }
                        ui.menu_button("Aa Formato", |ui| {
                            for op in TextOp::ALL {
                                if ui.button(op.label()).clicked() {
                                    if let Some(col) = self.selected_or_first_col() {
                                        self.push_step(Step::TextTransform { column: col, op });
                                    }
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                            if ui.button("Rellenar hacia abajo").clicked() {
                                if let Some(col) = self.selected_or_first_col() {
                                    self.push_step(Step::FillDown(col));
                                }
                                ui.close_menu();
                            }
                        });
                        if ui.button("✖ Quitar col.").clicked() {
                            if let Some(col) = self.selected_or_first_col() {
                                self.push_step(Step::RemoveColumns(vec![col]));
                                self.selected_col = None;
                            }
                        }
                    });

                    ui.separator();
                    if ui.button("Σ Agrupar por...").clicked() {
                        if let Some(col) = self.selected_or_first_col() {
                            self.modal = Some(EditorModal::GroupBy {
                                key_col: col.clone(),
                                agg_name: "Recuento".into(),
                                agg_op: AggOp::CountRows,
                                agg_col: col,
                            });
                        }
                    }
                    if ui.button("fx Columna personalizada...").clicked() {
                        self.modal = Some(EditorModal::CustomColumn {
                            name: "Personalizada".into(),
                            expression: String::new(),
                        });
                    }
                    if ui.button("# Índice").clicked() {
                        self.push_step(Step::AddIndexColumn {
                            name: "Índice".into(),
                            start: 1,
                        });
                    }
                });
            });

        // Formula bar
        egui::TopBottomPanel::top("pq_formula_bar")
            .exact_height(28.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        egui::RichText::new("fx")
                            .monospace()
                            .strong()
                            .color(if ui.visuals().dark_mode { egui::Color32::from_rgb(242, 200, 17) } else { egui::Color32::from_rgb(146, 98, 0) }),
                    );
                    ui.separator();
                    let formula = self
                        .queries
                        .get(self.active_query)
                        .map(|q| q.formula(self.applied_steps))
                        .unwrap_or_default();
                    ui.monospace(formula);
                });
            });

        // Left panel: Queries list
        egui::SidePanel::left("pq_queries")
            .default_width(185.0)
            .show(ctx, |ui| {
                ui.heading("Consultas");
                ui.separator();
                let mut switch_to = None;
                for (i, q) in self.queries.iter().enumerate() {
                    if ui
                        .selectable_label(i == self.active_query, format!("📋 {}", q.name))
                        .clicked()
                    {
                        switch_to = Some(i);
                    }
                }
                if let Some(i) = switch_to {
                    self.active_query = i;
                    self.applied_steps = self.queries[i].steps.len();
                    self.selected_col = None;
                    self.recompute();
                }
            });

        // Right panel: Query Settings & Applied Steps
        egui::SidePanel::right("pq_steps")
            .default_width(240.0)
            .show(ctx, |ui| {
                ui.heading("Configuración");
                ui.separator();
                if let Some(q) = self.queries.get_mut(self.active_query) {
                    ui.label("Nombre:");
                    ui.text_edit_singleline(&mut q.name);
                }
                ui.add_space(10.0);
                ui.label(egui::RichText::new("PASOS APLICADOS").strong());
                ui.separator();

                let step_names = self
                    .queries
                    .get(self.active_query)
                    .map(|q| q.step_names())
                    .unwrap_or_default();

                let mut jump_to: Option<usize> = None;
                let mut delete_step: Option<usize> = None;

                egui::ScrollArea::vertical()
                    .id_salt("pq_steps_scroll")
                    .show(ui, |ui| {
                        for (pos, label) in step_names.iter().enumerate() {
                            ui.horizontal(|ui| {
                                if pos > 0 {
                                    if ui.small_button("×").on_hover_text("Eliminar paso").clicked()
                                    {
                                        delete_step = Some(pos - 1);
                                    }
                                } else {
                                    ui.add_space(18.0);
                                }
                                let active = pos == self.applied_steps;
                                if ui.selectable_label(active, label).clicked() {
                                    jump_to = Some(pos);
                                }
                            });
                        }
                    });

                if let Some(idx) = delete_step {
                    if let Some(q) = self.queries.get_mut(self.active_query) {
                        if idx < q.steps.len() {
                            q.steps.remove(idx);
                            if self.applied_steps > idx {
                                self.applied_steps = self.applied_steps.saturating_sub(1);
                            }
                            self.recompute();
                        }
                    }
                } else if let Some(pos) = jump_to {
                    self.applied_steps = pos;
                    self.recompute();
                }
            });

        // Bottom status bar
        egui::TopBottomPanel::bottom("pq_status")
            .exact_height(24.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    match &self.cached_table {
                        Ok(t) => {
                            ui.weak(format!(
                                "{} columnas, {} filas",
                                t.column_count(),
                                t.row_count()
                            ));
                        }
                        Err(e) => {
                            ui.colored_label(
                                if ui.visuals().dark_mode { egui::Color32::LIGHT_RED } else { egui::Color32::from_rgb(185, 28, 28) },
                                format!("Error en paso {}: {}", e.step, e.message),
                            );
                        }
                    }
                });
            });

        // Center data grid
        egui::CentralPanel::default().show(ctx, |ui| {
            let mut pending_action = None;
            match &self.cached_table {
                Ok(t) => {
                    pending_action =
                        render_table_grid(ui, t, self.selected_col.as_deref(), true);
                }
                Err(e) => {
                    ui.colored_label(
                        if ui.visuals().dark_mode { egui::Color32::LIGHT_RED } else { egui::Color32::from_rgb(185, 28, 28) },
                        format!("Error al evaluar el paso {}: {}", e.step, e.message),
                    );
                    ui.weak("Puedes eliminar el paso con error en el panel derecho (PASOS APLICADOS).");
                }
            }
            if let Some(act) = pending_action {
                self.handle_grid_action(act);
            }
        });

        self.show_modal(ctx);
        close_result
    }

    fn handle_grid_action(&mut self, action: GridAction) {
        match action {
            GridAction::SelectColumn(c) => {
                self.selected_col = Some(c);
            }
            GridAction::ChangeType(c, dt) => {
                self.push_step(Step::ChangeTypes(vec![(c, dt)]));
            }
            GridAction::Sort(c, desc) => {
                self.push_step(Step::Sort {
                    column: c,
                    descending: desc,
                });
            }
            GridAction::RemoveColumn(c) => {
                self.push_step(Step::RemoveColumns(vec![c]));
                self.selected_col = None;
            }
            GridAction::DuplicateColumn(c) => {
                self.push_step(Step::DuplicateColumn(c));
            }
            GridAction::RenameColumn(c) => {
                self.modal = Some(EditorModal::Rename {
                    from: c.clone(),
                    to: c,
                });
            }
            GridAction::FilterColumn(c) => {
                self.modal = Some(EditorModal::Filter {
                    column: c,
                    op: FilterOp::Equals,
                    value: String::new(),
                });
            }
        }
    }

    fn show_modal(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.modal.take() else {
            return;
        };
        let mut keep_open = true;
        let mut step_to_push: Option<Step> = None;

        let cols: Vec<String> = self
            .cached_table
            .as_ref()
            .map(|t| t.column_names())
            .unwrap_or_default();

        match &mut modal {
            EditorModal::Filter { column, op, value } => {
                egui::Window::new(format!("Filtrar filas — {column}"))
                    .collapsible(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.screen_rect().center())
                    .show(ctx, |ui| {
                        egui::ComboBox::from_label("Condición")
                            .selected_text(op.label())
                            .show_ui(ui, |ui| {
                                for candidate in FilterOp::ALL {
                                    ui.selectable_value(op, candidate, candidate.label());
                                }
                            });
                        if op.needs_value() {
                            ui.horizontal(|ui| {
                                ui.label("Valor:");
                                ui.text_edit_singleline(value);
                            });
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("Aceptar").clicked() {
                                step_to_push = Some(Step::FilterRows {
                                    column: column.clone(),
                                    op: *op,
                                    value: value.clone(),
                                });
                                keep_open = false;
                            }
                            if ui.button("Cancelar").clicked() {
                                keep_open = false;
                            }
                        });
                    });
            }
            EditorModal::Replace {
                column,
                find,
                replace,
            } => {
                egui::Window::new(format!("Reemplazar valores — {column}"))
                    .collapsible(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.screen_rect().center())
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Valor que buscar:");
                            ui.text_edit_singleline(find);
                        });
                        ui.horizontal(|ui| {
                            ui.label("Reemplazar con:");
                            ui.text_edit_singleline(replace);
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("Aceptar").clicked() {
                                step_to_push = Some(Step::ReplaceValues {
                                    column: column.clone(),
                                    find: find.clone(),
                                    replace: replace.clone(),
                                });
                                keep_open = false;
                            }
                            if ui.button("Cancelar").clicked() {
                                keep_open = false;
                            }
                        });
                    });
            }
            EditorModal::Split { column, delimiter } => {
                egui::Window::new(format!("Dividir columna — {column}"))
                    .collapsible(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.screen_rect().center())
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Delimitador:");
                            ui.text_edit_singleline(delimiter);
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(!delimiter.is_empty(), egui::Button::new("Aceptar"))
                                .clicked()
                            {
                                step_to_push = Some(Step::SplitColumn {
                                    column: column.clone(),
                                    delimiter: delimiter.clone(),
                                });
                                keep_open = false;
                            }
                            if ui.button("Cancelar").clicked() {
                                keep_open = false;
                            }
                        });
                    });
            }
            EditorModal::Rename { from, to } => {
                egui::Window::new("Cambiar nombre de columna")
                    .collapsible(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.screen_rect().center())
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Nuevo nombre:");
                            ui.text_edit_singleline(to);
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(!to.trim().is_empty(), egui::Button::new("Aceptar"))
                                .clicked()
                            {
                                step_to_push = Some(Step::RenameColumn {
                                    from: from.clone(),
                                    to: to.trim().to_string(),
                                });
                                keep_open = false;
                            }
                            if ui.button("Cancelar").clicked() {
                                keep_open = false;
                            }
                        });
                    });
            }
            EditorModal::TopN { keep, count } => {
                let title = if *keep {
                    "Conservar filas superiores"
                } else {
                    "Quitar filas superiores"
                };
                egui::Window::new(title)
                    .collapsible(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.screen_rect().center())
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Número de filas:");
                            ui.text_edit_singleline(count);
                        });
                        ui.separator();
                        let parsed = count.trim().parse::<usize>().ok();
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(parsed.is_some(), egui::Button::new("Aceptar"))
                                .clicked()
                            {
                                if let Some(n) = parsed {
                                    step_to_push = Some(if *keep {
                                        Step::KeepTopRows(n)
                                    } else {
                                        Step::RemoveTopRows(n)
                                    });
                                }
                                keep_open = false;
                            }
                            if ui.button("Cancelar").clicked() {
                                keep_open = false;
                            }
                        });
                    });
            }
            EditorModal::CustomColumn { name, expression } => {
                egui::Window::new("Columna personalizada")
                    .collapsible(false)
                    .default_size([520.0, 320.0])
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.screen_rect().center())
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Nombre de la nueva columna:");
                            ui.text_edit_singleline(name);
                        });
                        ui.label("Fórmula personalizada (ej. [Precio] * [Cantidad] o if [Ventas] > 100 then \"Alta\" else \"Baja\"):");
                        ui.add(
                            egui::TextEdit::multiline(expression)
                                .code_editor()
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                        ui.label(egui::RichText::new("Insertar columna:").small());
                        ui.horizontal_wrapped(|ui| {
                            for c in &cols {
                                if ui.small_button(format!("[{c}]")).clicked() {
                                    expression.push_str(&format!("[{c}]"));
                                }
                            }
                        });
                        ui.label(egui::RichText::new("Funciones disponibles:").small());
                        ui.horizontal_wrapped(|ui| {
                            for f in function_names() {
                                if ui.small_button(f).clicked() {
                                    expression.push_str(f);
                                }
                            }
                        });
                        ui.separator();
                        let valid = !name.trim().is_empty() && !expression.trim().is_empty();
                        ui.horizontal(|ui| {
                            if ui.add_enabled(valid, egui::Button::new("Aceptar")).clicked() {
                                step_to_push = Some(Step::AddCustomColumn {
                                    name: name.trim().to_string(),
                                    expression: expression.clone(),
                                });
                                keep_open = false;
                            }
                            if ui.button("Cancelar").clicked() {
                                keep_open = false;
                            }
                        });
                    });
            }
            EditorModal::GroupBy {
                key_col,
                agg_name,
                agg_op,
                agg_col,
            } => {
                egui::Window::new("Agrupar por")
                    .collapsible(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.screen_rect().center())
                    .show(ctx, |ui| {
                        egui::ComboBox::from_label("Agrupar por columna")
                            .selected_text(key_col.as_str())
                            .show_ui(ui, |ui| {
                                for c in &cols {
                                    ui.selectable_value(key_col, c.clone(), c);
                                }
                            });
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label("Nombre nueva columna:");
                            ui.text_edit_singleline(agg_name);
                        });
                        egui::ComboBox::from_label("Operación")
                            .selected_text(agg_op.label())
                            .show_ui(ui, |ui| {
                                for op in AggOp::ALL {
                                    ui.selectable_value(agg_op, op, op.label());
                                }
                            });
                        if agg_op.needs_column() {
                            egui::ComboBox::from_label("Columna")
                                .selected_text(agg_col.as_str())
                                .show_ui(ui, |ui| {
                                    for c in &cols {
                                        ui.selectable_value(agg_col, c.clone(), c);
                                    }
                                });
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !agg_name.trim().is_empty(),
                                    egui::Button::new("Aceptar"),
                                )
                                .clicked()
                            {
                                step_to_push = Some(Step::GroupBy {
                                    keys: vec![key_col.clone()],
                                    aggregations: vec![Aggregation {
                                        name: agg_name.trim().to_string(),
                                        op: *agg_op,
                                        column: agg_col.clone(),
                                    }],
                                });
                                keep_open = false;
                            }
                            if ui.button("Cancelar").clicked() {
                                keep_open = false;
                            }
                        });
                    });
            }
        }

        if let Some(s) = step_to_push {
            self.push_step(s);
        }
        if keep_open {
            self.modal = Some(modal);
        }
    }
}
