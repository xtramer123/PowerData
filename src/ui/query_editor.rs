//! Power Query Editor window/view: ribbon, queries list, formula bar,
//! virtualized data preview, and Applied Steps panel.

use crate::data::expr::function_names;
use crate::data::query::{Query, StepError};
use crate::data::table::Table;
use crate::data::transform::{profile_column, AggOp, Aggregation, FilterOp, Step, TextOp};
use crate::ui::table_grid::{render_table_grid, GridAction};
use eframe::egui;

pub struct QueryEditor {
    pub queries: Vec<Query>,
    pub active_query: usize,
    /// Number of steps applied for preview (0 = Origen, steps.len() = all).
    pub applied_steps: usize,
    pub selected_col: Option<String>,
    show_profile: bool,
    profile_full: bool,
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
    BottomN {
        keep: bool,
        count: String,
    },
    CustomColumn {
        name: String,
        expression: String,
    },
    ConditionalColumn {
        name: String,
        source_col: String,
        op: FilterOp,
        compare_value: String,
        then_value: String,
        else_value: String,
    },
    MergeColumns {
        selected: Vec<String>,
        separator: String,
        new_name: String,
    },
    Unpivot {
        other_columns: bool,
        selected: Vec<String>,
        attribute_name: String,
        value_name: String,
    },
    Pivot {
        names_col: String,
        values_col: String,
        agg: AggOp,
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
            show_profile: true,
            profile_full: false,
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
                            egui::RichText::new("Cerrar y aplicar")
                                .strong()
                                .color(if ui.visuals().dark_mode {
                                    egui::Color32::from_rgb(134, 239, 172)
                                } else {
                                    egui::Color32::from_rgb(21, 128, 61)
                                }),
                        )
                        .clicked()
                    {
                        close_result = Some(true);
                    }
                    if ui.button("Descartar").clicked() {
                        close_result = Some(false);
                    }
                    ui.separator();

                    if ui.button("Actualizar").clicked() {
                        if let Some(q) = self.queries.get_mut(self.active_query) {
                            let _ = q.refresh();
                            self.recompute();
                        }
                    }

                    ui.separator();
                    if ui.button("1a fila = encabezado").clicked() {
                        self.push_step(Step::PromoteHeaders);
                    }
                    if ui.button("Degradar encabezado").clicked() {
                        self.push_step(Step::DemoteHeaders);
                    }

                    ui.separator();
                    ui.menu_button("Filas", |ui| {
                        if ui.button("Conservar primeras filas...").clicked() {
                            self.modal = Some(EditorModal::TopN {
                                keep: true,
                                count: "10".into(),
                            });
                            ui.close_menu();
                        }
                        if ui.button("Quitar primeras filas...").clicked() {
                            self.modal = Some(EditorModal::TopN {
                                keep: false,
                                count: "1".into(),
                            });
                            ui.close_menu();
                        }
                        if ui.button("Conservar últimas filas...").clicked() {
                            self.modal = Some(EditorModal::BottomN {
                                keep: true,
                                count: "10".into(),
                            });
                            ui.close_menu();
                        }
                        if ui.button("Quitar últimas filas...").clicked() {
                            self.modal = Some(EditorModal::BottomN {
                                keep: false,
                                count: "1".into(),
                            });
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Invertir filas").clicked() {
                            self.push_step(Step::ReverseRows);
                            ui.close_menu();
                        }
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

                    ui.separator();
                    ui.toggle_value(&mut self.show_profile, "Perfil de columna");
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let has_col = self.selected_or_first_col().is_some();

                    ui.add_enabled_ui(has_col, |ui| {
                        if ui.button("Filtrar").clicked() {
                            if let Some(col) = self.selected_or_first_col() {
                                self.modal = Some(EditorModal::Filter {
                                    column: col,
                                    op: FilterOp::Equals,
                                    value: String::new(),
                                });
                            }
                        }
                        if ui.button("Dividir col.").clicked() {
                            if let Some(col) = self.selected_or_first_col() {
                                self.modal = Some(EditorModal::Split {
                                    column: col,
                                    delimiter: "-".into(),
                                });
                            }
                        }
                        if ui.button("Reemplazar").clicked() {
                            if let Some(col) = self.selected_or_first_col() {
                                self.modal = Some(EditorModal::Replace {
                                    column: col,
                                    find: String::new(),
                                    replace: String::new(),
                                });
                            }
                        }
                        ui.menu_button("Transformar", |ui| {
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
                            if ui.button("Rellenar hacia arriba").clicked() {
                                if let Some(col) = self.selected_or_first_col() {
                                    self.push_step(Step::FillUp(col));
                                }
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui.button("Combinar columnas...").clicked() {
                                let initial = self.selected_or_first_col().into_iter().collect();
                                self.modal = Some(EditorModal::MergeColumns {
                                    selected: initial,
                                    separator: " - ".into(),
                                    new_name: "Combinada".into(),
                                });
                                ui.close_menu();
                            }
                            if ui.button("Anular dinamización (Unpivot)...").clicked() {
                                let initial = self.selected_or_first_col().into_iter().collect();
                                self.modal = Some(EditorModal::Unpivot {
                                    other_columns: false,
                                    selected: initial,
                                    attribute_name: "Atributo".into(),
                                    value_name: "Valor".into(),
                                });
                                ui.close_menu();
                            }
                            if ui.button("Columna dinámica (Pivot)...").clicked() {
                                let names = self.selected_or_first_col().unwrap_or_default();
                                let vals = self
                                    .cached_table
                                    .as_ref()
                                    .ok()
                                    .and_then(|t| {
                                        t.columns
                                            .iter()
                                            .find(|c| c.name != names)
                                            .map(|c| c.name.clone())
                                    })
                                    .unwrap_or_else(|| names.clone());
                                self.modal = Some(EditorModal::Pivot {
                                    names_col: names,
                                    values_col: vals,
                                    agg: AggOp::Sum,
                                });
                                ui.close_menu();
                            }
                        });
                        if ui.button("Quitar col.").clicked() {
                            if let Some(col) = self.selected_or_first_col() {
                                self.push_step(Step::RemoveColumns(vec![col]));
                                self.selected_col = None;
                            }
                        }
                    });

                    ui.separator();
                    if ui.button("Agrupar por...").clicked() {
                        if let Some(col) = self.selected_or_first_col() {
                            self.modal = Some(EditorModal::GroupBy {
                                key_col: col.clone(),
                                agg_name: "Recuento".into(),
                                agg_op: AggOp::CountRows,
                                agg_col: col,
                            });
                        }
                    }
                    ui.menu_button("Agregar columna", |ui| {
                        if ui.button("Columna personalizada (fx)...").clicked() {
                            self.modal = Some(EditorModal::CustomColumn {
                                name: "Personalizada".into(),
                                expression: String::new(),
                            });
                            ui.close_menu();
                        }
                        if ui.button("Columna condicional...").clicked() {
                            let src = self.selected_or_first_col().unwrap_or_default();
                            self.modal = Some(EditorModal::ConditionalColumn {
                                name: "Condicional".into(),
                                source_col: src,
                                op: FilterOp::GreaterThan,
                                compare_value: "0".into(),
                                then_value: "Sí".into(),
                                else_value: "No".into(),
                            });
                            ui.close_menu();
                        }
                        if ui.button("Columna de índice (1..N)").clicked() {
                            self.push_step(Step::AddIndexColumn {
                                name: "Índice".into(),
                                start: 1,
                            });
                            ui.close_menu();
                        }
                    });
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
                        .selectable_label(i == self.active_query, q.name.as_str())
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

        // Center data grid (+ optional Power Query Data Profiling bar)
        egui::CentralPanel::default().show(ctx, |ui| {
            let mut pending_action = None;
            match &self.cached_table {
                Ok(t) => {
                    if self.show_profile {
                        if let Some(col_name) = self.selected_or_first_col() {
                            let max_rows = (!self.profile_full).then_some(1000);
                            if let Some(prof) = profile_column(t, &col_name, max_rows) {
                                ui.group(|ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        let tot = prof.total.max(1) as f64;
                                        ui.strong(format!("Perfil: {col_name}"));
                                        ui.separator();
                                        ui.label(format!(
                                            "Válidos: {:.0}% ({})",
                                            prof.valid as f64 * 100.0 / tot,
                                            prof.valid
                                        ));
                                        ui.label(format!(
                                            "Vacíos: {:.0}% ({})",
                                            prof.empty as f64 * 100.0 / tot,
                                            prof.empty
                                        ));
                                        ui.label(format!(
                                            "Errores: {:.0}% ({})",
                                            prof.errors as f64 * 100.0 / tot,
                                            prof.errors
                                        ));
                                        ui.separator();
                                        ui.label(format!("Distintos: {}", prof.distinct));
                                        ui.label(format!("Únicos: {}", prof.unique));
                                        if let Some(mn) = &prof.min {
                                            ui.label(format!("Mín: {mn}"));
                                        }
                                        if let Some(mx) = &prof.max {
                                            ui.label(format!("Máx: {mx}"));
                                        }
                                        if let Some(mean) = prof.mean {
                                            ui.label(format!("Prom: {mean:.2}"));
                                        }
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                let lbl = if self.profile_full {
                                                    "Base: todo"
                                                } else {
                                                    "Base: 1000 filas"
                                                };
                                                if ui.small_button(lbl).clicked() {
                                                    self.profile_full = !self.profile_full;
                                                }
                                            },
                                        );
                                    });
                                });
                            }
                        }
                    }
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
            EditorModal::BottomN { keep, count } => {
                let title = if *keep {
                    "Conservar últimas filas"
                } else {
                    "Quitar últimas filas"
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
                        ui.horizontal(|ui| {
                            let parsed = count.trim().parse::<usize>().ok();
                            if ui.add_enabled(parsed.is_some(), egui::Button::new("Aceptar")).clicked() {
                                let n = parsed.unwrap();
                                step_to_push = Some(if *keep {
                                    Step::KeepBottomRows(n)
                                } else {
                                    Step::RemoveBottomRows(n)
                                });
                                keep_open = false;
                            }
                            if ui.button("Cancelar").clicked() {
                                keep_open = false;
                            }
                        });
                    });
            }
            EditorModal::ConditionalColumn {
                name,
                source_col,
                op,
                compare_value,
                then_value,
                else_value,
            } => {
                egui::Window::new("Columna condicional")
                    .collapsible(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.screen_rect().center())
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Nombre nueva columna:");
                            ui.text_edit_singleline(name);
                        });
                        egui::ComboBox::from_label("Si columna")
                            .selected_text(source_col.as_str())
                            .show_ui(ui, |ui| {
                                for c in &cols {
                                    ui.selectable_value(source_col, c.clone(), c);
                                }
                            });
                        egui::ComboBox::from_label("Operador")
                            .selected_text(op.label())
                            .show_ui(ui, |ui| {
                                for cand in FilterOp::ALL {
                                    ui.selectable_value(op, cand, cand.label());
                                }
                            });
                        if op.needs_value() {
                            ui.horizontal(|ui| {
                                ui.label("Valor:");
                                ui.text_edit_singleline(compare_value);
                            });
                        }
                        ui.horizontal(|ui| {
                            ui.label("Entonces:");
                            ui.text_edit_singleline(then_value);
                        });
                        ui.horizontal(|ui| {
                            ui.label("Si no:");
                            ui.text_edit_singleline(else_value);
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            let ok = !name.trim().is_empty() && !source_col.is_empty();
                            if ui.add_enabled(ok, egui::Button::new("Aceptar")).clicked() {
                                step_to_push = Some(Step::ConditionalColumn {
                                    name: name.trim().to_string(),
                                    source_col: source_col.clone(),
                                    op: *op,
                                    compare_value: compare_value.clone(),
                                    then_value: then_value.clone(),
                                    else_value: else_value.clone(),
                                });
                                keep_open = false;
                            }
                            if ui.button("Cancelar").clicked() {
                                keep_open = false;
                            }
                        });
                    });
            }
            EditorModal::MergeColumns {
                selected,
                separator,
                new_name,
            } => {
                egui::Window::new("Combinar columnas")
                    .collapsible(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.screen_rect().center())
                    .show(ctx, |ui| {
                        ui.label("Selecciona las columnas:");
                        egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                            for c in &cols {
                                let mut checked = selected.contains(c);
                                if ui.checkbox(&mut checked, c).changed() {
                                    if checked && !selected.contains(c) {
                                        selected.push(c.clone());
                                    } else if !checked {
                                        selected.retain(|x| x != c);
                                    }
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Separador:");
                            ui.text_edit_singleline(separator);
                        });
                        ui.horizontal(|ui| {
                            ui.label("Nombre nueva columna:");
                            ui.text_edit_singleline(new_name);
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            let ok = !selected.is_empty() && !new_name.trim().is_empty();
                            if ui.add_enabled(ok, egui::Button::new("Aceptar")).clicked() {
                                step_to_push = Some(Step::MergeColumns {
                                    columns: selected.clone(),
                                    separator: separator.clone(),
                                    new_name: new_name.trim().to_string(),
                                });
                                keep_open = false;
                            }
                            if ui.button("Cancelar").clicked() {
                                keep_open = false;
                            }
                        });
                    });
            }
            EditorModal::Unpivot {
                other_columns,
                selected,
                attribute_name,
                value_name,
            } => {
                egui::Window::new("Anular dinamización (Unpivot)")
                    .collapsible(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.screen_rect().center())
                    .show(ctx, |ui| {
                        ui.checkbox(other_columns, "Anular las otras columnas (conservar las marcadas)");
                        egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                            for c in &cols {
                                let mut checked = selected.contains(c);
                                if ui.checkbox(&mut checked, c).changed() {
                                    if checked && !selected.contains(c) {
                                        selected.push(c.clone());
                                    } else if !checked {
                                        selected.retain(|x| x != c);
                                    }
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Columna atributo:");
                            ui.text_edit_singleline(attribute_name);
                        });
                        ui.horizontal(|ui| {
                            ui.label("Columna valor:");
                            ui.text_edit_singleline(value_name);
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            let ok = !attribute_name.trim().is_empty() && !value_name.trim().is_empty() && (*other_columns || !selected.is_empty());
                            if ui.add_enabled(ok, egui::Button::new("Aceptar")).clicked() {
                                step_to_push = Some(if *other_columns {
                                    Step::UnpivotOtherColumns {
                                        keep_columns: selected.clone(),
                                        attribute_name: attribute_name.trim().to_string(),
                                        value_name: value_name.trim().to_string(),
                                    }
                                } else {
                                    Step::UnpivotColumns {
                                        columns: selected.clone(),
                                        attribute_name: attribute_name.trim().to_string(),
                                        value_name: value_name.trim().to_string(),
                                    }
                                });
                                keep_open = false;
                            }
                            if ui.button("Cancelar").clicked() {
                                keep_open = false;
                            }
                        });
                    });
            }
            EditorModal::Pivot {
                names_col,
                values_col,
                agg,
            } => {
                egui::Window::new("Columna dinámica (Pivot)")
                    .collapsible(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.screen_rect().center())
                    .show(ctx, |ui| {
                        egui::ComboBox::from_label("Columna de nombres")
                            .selected_text(names_col.as_str())
                            .show_ui(ui, |ui| {
                                for c in &cols {
                                    ui.selectable_value(names_col, c.clone(), c);
                                }
                            });
                        egui::ComboBox::from_label("Columna de valores")
                            .selected_text(values_col.as_str())
                            .show_ui(ui, |ui| {
                                for c in &cols {
                                    ui.selectable_value(values_col, c.clone(), c);
                                }
                            });
                        egui::ComboBox::from_label("Agregación")
                            .selected_text(agg.label())
                            .show_ui(ui, |ui| {
                                for op in AggOp::ALL {
                                    ui.selectable_value(agg, op, op.label());
                                }
                            });
                        ui.separator();
                        ui.horizontal(|ui| {
                            let ok = !names_col.is_empty() && !values_col.is_empty() && names_col != values_col;
                            if ui.add_enabled(ok, egui::Button::new("Aceptar")).clicked() {
                                step_to_push = Some(Step::PivotColumn {
                                    names_column: names_col.clone(),
                                    values_column: values_col.clone(),
                                    agg: *agg,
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
