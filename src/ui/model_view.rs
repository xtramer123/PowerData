//! Interactive Database Model View (ER Diagram) like Power BI's Model tab.
//! Displays table cards that can be dragged around, and relationship lines
//! with cardinality (1 : *).

pub use crate::data::table::{Cardinality, Relationship, Table};
use crate::pbix::DataTable;
use eframe::egui;
use std::collections::HashMap;

#[derive(Default)]
pub struct ModelDiagramState {
    pub positions: HashMap<String, egui::Pos2>,
    pub relationships: Vec<Relationship>,
    pub new_rel_modal: Option<NewRelModal>,
    pub show_pbix_internals: bool,
    pub detect_feedback: Option<String>,
}

pub struct NewRelModal {
    pub editing_index: Option<usize>,
    pub from_table: String,
    pub from_col: String,
    pub to_table: String,
    pub to_col: String,
    pub cardinality: Cardinality,
}

impl ModelDiagramState {
    #[allow(dead_code)]
    pub fn with_sample_relationships() -> Self {
        Self {
            positions: HashMap::new(),
            relationships: vec![
                Relationship {
                    from_table: "Ventas".into(),
                    from_col: "Total".into(),
                    to_table: "Producto".into(),
                    to_col: "Nombre".into(),
                    cardinality: Cardinality::ManyToOne,
                },
                Relationship {
                    from_table: "Ventas".into(),
                    from_col: "Unidades".into(),
                    to_table: "Calendario".into(),
                    to_col: "Año".into(),
                    cardinality: Cardinality::ManyToOne,
                },
                Relationship {
                    from_table: "Ventas".into(),
                    from_col: "MargenPct".into(),
                    to_table: "Región".into(),
                    to_col: "Nombre".into(),
                    cardinality: Cardinality::ManyToOne,
                },
            ],
            new_rel_modal: None,
            show_pbix_internals: false,
            detect_feedback: None,
        }
    }
}

pub enum ModelAction {
    NewMeasure(String),
    NewColumn(String),
    NewTable(String),
    ViewData(String),
    EditQuery(String),
    RefreshQuery(String),
    ExportCsv(String),
    DeleteTable(String),
}

struct DiagramTable<'a> {
    name: &'a str,
    columns: Vec<(String, &'static str)>,
    row_count: Option<usize>,
}

pub fn render_model_diagram(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    state: &mut ModelDiagramState,
    loaded_tables: &[Table],
    pbix_tables: &[DataTable],
    pbix_entries: &[String],
    warnings: &[String],
) -> Option<ModelAction> {
    // Combine loaded tables and PBIX schema tables (loaded takes precedence)
    let mut tables: Vec<DiagramTable<'_>> = Vec::new();
    for t in loaded_tables {
        tables.push(DiagramTable {
            name: &t.name,
            columns: t
                .columns
                .iter()
                .map(|c| (c.name.clone(), c.dtype.icon()))
                .collect(),
            row_count: Some(t.row_count()),
        });
    }
    for t in pbix_tables {
        if !tables.iter().any(|x| x.name == t.name) {
            tables.push(DiagramTable {
                name: &t.name,
                columns: t.columns.iter().map(|c| (c.clone(), "•")).collect(),
                row_count: None,
            });
        }
    }

    // Top toolbar of Model View
    ui.horizontal(|ui| {
        ui.heading("Vista de Modelo (Diagrama ER)");
        ui.separator();
        if ui
            .add_enabled(tables.len() >= 2, egui::Button::new("+ Nueva relación"))
            .clicked()
        {
            let t0 = tables[0].name.to_string();
            let c0 = tables[0]
                .columns
                .first()
                .map(|c| c.0.clone())
                .unwrap_or_default();
            let t1 = tables[1].name.to_string();
            let c1 = tables[1]
                .columns
                .first()
                .map(|c| c.0.clone())
                .unwrap_or_default();
            state.new_rel_modal = Some(NewRelModal {
                editing_index: None,
                from_table: t0,
                from_col: c0,
                to_table: t1,
                to_col: c1,
                cardinality: Cardinality::ManyToOne,
            });
        }
        if ui
            .add_enabled(
                loaded_tables.len() >= 2,
                egui::Button::new("Autodetectar relaciones"),
            )
            .clicked()
        {
            let found =
                crate::data::table::auto_detect_relationships(loaded_tables, &state.relationships);
            let count = found.len();
            state.relationships.extend(found);
            state.detect_feedback = Some(if count > 0 {
                format!("Se detectaron {count} relaciones nuevas.")
            } else {
                "No se encontraron relaciones nuevas por nombre y clave única.".to_string()
            });
        }
        if ui.button("Auto-ordenar").clicked() {
            state.positions.clear();
        }
        ui.checkbox(&mut state.show_pbix_internals, "Ver estructura ZIP del PBIX");
    });
    ui.separator();

    let mut clear_detect_feedback = false;
    if let Some(msg) = &state.detect_feedback {
        ui.horizontal(|ui| {
            ui.label(msg);
            if ui.small_button("x").clicked() {
                clear_detect_feedback = true;
            }
        });
        ui.separator();
    }
    if clear_detect_feedback {
        state.detect_feedback = None;
    }

    if state.show_pbix_internals {
        egui::CollapsingHeader::new(format!("Estructura PBIX ({} entradas)", pbix_entries.len()))
            .default_open(true)
            .show(ui, |ui| {
                for w in warnings {
                    ui.colored_label(warn_color(ui), format!("Aviso: {w}"));
                }
                ui.horizontal_wrapped(|ui| {
                    for e in pbix_entries {
                        ui.monospace(e);
                    }
                });
            });
        ui.separator();
    }

    if tables.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.label("No hay tablas en el modelo. Usa 'Obtener datos' para importar un CSV o Excel.");
        });
        return None;
    }

    if tables.len() >= 2 {
        let unlinked: Vec<&str> = tables
            .iter()
            .filter(|t| {
                !state
                    .relationships
                    .iter()
                    .any(|r| r.from_table == t.name || r.to_table == t.name)
            })
            .map(|t| t.name)
            .collect();
        if state.relationships.is_empty() {
            ui.colored_label(
                warn_color(ui),
                "Aviso: no hay relación entre las tablas del modelo. Usa '+ Nueva relación' o haz clic derecho sobre una tabla.",
            );
        } else if !unlinked.is_empty() {
            ui.colored_label(
                warn_color(ui),
                format!("Aviso: tablas sin relación: {}", unlinked.join(", ")),
            );
        }
    }

    // Allocate canvas area
    let avail = ui.available_rect_before_wrap();
    let (canvas_resp, painter) = ui.allocate_painter(avail.size(), egui::Sense::hover());

    // Subtle dot grid background
    painter.rect_filled(avail, 0.0, egui::Color32::from_rgb(28, 30, 34));
    let step = 28.0_f32;
    let mut gx = avail.min.x + 14.0;
    while gx < avail.max.x {
        let mut gy = avail.min.y + 14.0;
        while gy < avail.max.y {
            painter.circle_filled(
                egui::pos2(gx, gy),
                1.0,
                egui::Color32::from_rgb(55, 58, 66),
            );
            gy += step;
        }
        gx += step;
    }

    // Assign default grid positions for any new tables
    let card_w = 210.0_f32;
    for (idx, t) in tables.iter().enumerate() {
        state.positions.entry(t.name.to_string()).or_insert_with(|| {
            let col = (idx % 3) as f32;
            let row = (idx / 3) as f32;
            egui::pos2(avail.min.x + 40.0 + col * 270.0, avail.min.y + 36.0 + row * 230.0)
        });
    }

    // Compute card rects
    let mut card_rects: HashMap<String, egui::Rect> = HashMap::new();
    for t in &tables {
        let pos = state.positions[t.name];
        let header_h = 30.0_f32;
        let body_h = (t.columns.len().max(1) as f32 * 20.0 + 12.0).min(200.0);
        let rect = egui::Rect::from_min_size(pos, egui::vec2(card_w, header_h + body_h));
        card_rects.insert(t.name.to_string(), rect);
    }

    // Draw relationship lines behind cards
    let mut remove_rel_idx: Option<usize> = None;
    for (r_idx, rel) in state.relationships.iter().enumerate() {
        let (Some(r1), Some(r2)) = (
            card_rects.get(&rel.from_table),
            card_rects.get(&rel.to_table),
        ) else {
            continue;
        };
        let (p1, p2) = connection_points(*r1, *r2);
        let line_color = egui::Color32::from_rgb(242, 200, 17);
        painter.line_segment([p1, p2], egui::Stroke::new(2.0_f32, line_color));

        // Cardinality badges near endpoints
        let (b1, b2) = rel.cardinality.badges();
        let dir = (p2 - p1).normalized();
        let bp1 = p1 + dir * 16.0;
        let bp2 = p2 - dir * 16.0;
        draw_badge(&painter, bp1, b1);
        draw_badge(&painter, bp2, b2);

        // Midpoint delete/info pill
        let mid = p1.lerp(p2, 0.5);
        let pill_rect = egui::Rect::from_center_size(mid, egui::vec2(20.0, 20.0));
        let pill_id = canvas_resp.id.with(("rel_del", r_idx));
        let pill_resp = ui.interact(pill_rect, pill_id, egui::Sense::click());
        let bg = if pill_resp.hovered() {
            egui::Color32::from_rgb(200, 60, 60)
        } else {
            egui::Color32::from_rgb(45, 48, 56)
        };
        painter.circle_filled(mid, 9.0, bg);
        painter.circle_stroke(mid, 9.0, egui::Stroke::new(1.0_f32, line_color));
        painter.text(
            mid,
            egui::Align2::CENTER_CENTER,
            "×",
            egui::FontId::proportional(12.0),
            egui::Color32::WHITE,
        );
        if pill_resp
            .on_hover_text(format!(
                "{}.{} → {}.{} ({})\nClic para eliminar relación",
                rel.from_table,
                rel.from_col,
                rel.to_table,
                rel.to_col,
                rel.cardinality.label()
            ))
            .clicked()
        {
            remove_rel_idx = Some(r_idx);
        }
    }
    if let Some(idx) = remove_rel_idx {
        state.relationships.remove(idx);
    }

    // Draw draggable table cards
    let mut action: Option<ModelAction> = None;
    let mut open_rel_from: Option<String> = None;
    for t in &tables {
        let rect = card_rects[t.name];
        let header_rect =
            egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), 30.0));

        // Body click interaction for right-click context menu anywhere on the card
        let card_id = canvas_resp.id.with(("table_card_ctx", t.name));
        let card_resp = ui.interact(rect, card_id, egui::Sense::click());

        // Drag interaction on header
        let drag_id = canvas_resp.id.with(("table_card", t.name));
        let drag_resp = ui.interact(header_rect, drag_id, egui::Sense::click_and_drag());
        if drag_resp.dragged() {
            if let Some(pos) = state.positions.get_mut(t.name) {
                *pos += drag_resp.drag_delta();
                pos.x = pos.x.clamp(avail.min.x, (avail.max.x - card_w).max(avail.min.x));
                pos.y = pos.y.clamp(avail.min.y, (avail.max.y - 60.0).max(avail.min.y));
            }
        }

        let mut show_menu = |ui: &mut egui::Ui| {
            if ui.button("Nueva medida (DAX)...").clicked() {
                action = Some(ModelAction::NewMeasure(t.name.to_string()));
                ui.close_menu();
            }
            if ui.button("Nueva columna (DAX)...").clicked() {
                action = Some(ModelAction::NewColumn(t.name.to_string()));
                ui.close_menu();
            }
            if ui.button("Nueva tabla (DAX)...").clicked() {
                action = Some(ModelAction::NewTable(t.name.to_string()));
                ui.close_menu();
            }
            ui.separator();
            if ui.button("Nueva relación...").clicked() {
                open_rel_from = Some(t.name.to_string());
                ui.close_menu();
            }
            if t.row_count.is_some() {
                if ui.button("Ver datos").clicked() {
                    action = Some(ModelAction::ViewData(t.name.to_string()));
                    ui.close_menu();
                }
                if ui.button("Exportar a CSV...").clicked() {
                    action = Some(ModelAction::ExportCsv(t.name.to_string()));
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("Editar consulta (Power Query)").clicked() {
                    action = Some(ModelAction::EditQuery(t.name.to_string()));
                    ui.close_menu();
                }
                if ui.button("Actualizar datos").clicked() {
                    action = Some(ModelAction::RefreshQuery(t.name.to_string()));
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("Eliminar tabla").clicked() {
                    action = Some(ModelAction::DeleteTable(t.name.to_string()));
                    ui.close_menu();
                }
            }
        };
        drag_resp.context_menu(&mut show_menu);
        card_resp.context_menu(&mut show_menu);

        // Card shadow & body
        painter.rect_filled(
            rect.translate(egui::vec2(3.0, 3.0)),
            5.0,
            egui::Color32::from_black_alpha(70),
        );
        painter.rect_filled(rect, 5.0, egui::Color32::from_rgb(38, 41, 48));
        painter.rect_stroke(
            rect,
            5.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(75, 80, 92)),
            egui::StrokeKind::Outside,
        );

        // Header bar
        painter.rect_filled(
            header_rect,
            egui::CornerRadius {
                nw: 5,
                ne: 5,
                sw: 0,
                se: 0,
            },
            egui::Color32::from_rgb(52, 58, 70),
        );
        painter.text(
            header_rect.min + egui::vec2(10.0, 7.0),
            egui::Align2::LEFT_TOP,
            t.name,
            egui::FontId::proportional(13.5),
            egui::Color32::WHITE,
        );
        if let Some(rc) = t.row_count {
            painter.text(
                egui::pos2(header_rect.max.x - 8.0, header_rect.min.y + 9.0),
                egui::Align2::RIGHT_TOP,
                format!("{rc} filas"),
                egui::FontId::proportional(10.5),
                egui::Color32::from_rgb(170, 178, 190),
            );
        }

        // Columns list inside card
        let mut cy = header_rect.max.y + 6.0;
        for (col_name, icon) in t.columns.iter().take(9) {
            painter.text(
                egui::pos2(rect.min.x + 10.0, cy),
                egui::Align2::LEFT_TOP,
                icon,
                egui::FontId::monospace(10.0),
                egui::Color32::from_rgb(120, 185, 245),
            );
            painter.text(
                egui::pos2(rect.min.x + 48.0, cy),
                egui::Align2::LEFT_TOP,
                col_name,
                egui::FontId::proportional(12.0),
                egui::Color32::from_rgb(220, 224, 232),
            );
            cy += 20.0;
        }
        if t.columns.len() > 9 {
            painter.text(
                egui::pos2(rect.min.x + 10.0, cy),
                egui::Align2::LEFT_TOP,
                format!("... +{} columnas más", t.columns.len() - 9),
                egui::FontId::proportional(10.5),
                egui::Color32::from_gray(150),
            );
        }
    }

    if let Some(from_t) = open_rel_from {
        let c0 = tables
            .iter()
            .find(|t| t.name == from_t)
            .and_then(|t| t.columns.first().map(|c| c.0.clone()))
            .unwrap_or_default();
        let to_t = tables
            .iter()
            .find(|t| t.name != from_t)
            .map(|t| t.name.to_string())
            .unwrap_or_else(|| from_t.clone());
        let c1 = tables
            .iter()
            .find(|t| t.name == to_t)
            .and_then(|t| t.columns.first().map(|c| c.0.clone()))
            .unwrap_or_default();
        state.new_rel_modal = Some(NewRelModal {
            editing_index: None,
            from_table: from_t,
            from_col: c0,
            to_table: to_t,
            to_col: c1,
            cardinality: Cardinality::ManyToOne,
        });
    }

    // Modal to create or edit a relationship
    if let Some(mut modal) = state.new_rel_modal.take() {
        let mut keep_open = true;
        let table_names: Vec<String> = tables.iter().map(|t| t.name.to_string()).collect();
        let win_title = if modal.editing_index.is_some() {
            "Editar relación entre tablas"
        } else {
            "Crear relación entre tablas"
        };

        egui::Window::new(win_title)
            .collapsible(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Tabla origen:");
                    egui::ComboBox::from_id_salt("rel_t1")
                        .selected_text(&modal.from_table)
                        .show_ui(ui, |ui| {
                            for tn in &table_names {
                                if ui
                                    .selectable_value(&mut modal.from_table, tn.clone(), tn)
                                    .changed()
                                {
                                    if let Some(t) = tables.iter().find(|x| x.name == tn) {
                                        modal.from_col = t
                                            .columns
                                            .first()
                                            .map(|c| c.0.clone())
                                            .unwrap_or_default();
                                    }
                                }
                            }
                        });
                    egui::ComboBox::from_id_salt("rel_c1")
                        .selected_text(&modal.from_col)
                        .show_ui(ui, |ui| {
                            if let Some(t) = tables.iter().find(|x| x.name == modal.from_table) {
                                for (cn, _) in &t.columns {
                                    ui.selectable_value(&mut modal.from_col, cn.clone(), cn);
                                }
                            }
                        });
                });

                ui.horizontal(|ui| {
                    ui.label("Tabla destino:");
                    egui::ComboBox::from_id_salt("rel_t2")
                        .selected_text(&modal.to_table)
                        .show_ui(ui, |ui| {
                            for tn in &table_names {
                                if ui
                                    .selectable_value(&mut modal.to_table, tn.clone(), tn)
                                    .changed()
                                {
                                    if let Some(t) = tables.iter().find(|x| x.name == tn) {
                                        modal.to_col = t
                                            .columns
                                            .first()
                                            .map(|c| c.0.clone())
                                            .unwrap_or_default();
                                    }
                                }
                            }
                        });
                    egui::ComboBox::from_id_salt("rel_c2")
                        .selected_text(&modal.to_col)
                        .show_ui(ui, |ui| {
                            if let Some(t) = tables.iter().find(|x| x.name == modal.to_table) {
                                for (cn, _) in &t.columns {
                                    ui.selectable_value(&mut modal.to_col, cn.clone(), cn);
                                }
                            }
                        });
                });

                egui::ComboBox::from_label("Cardinalidad")
                    .selected_text(modal.cardinality.label())
                    .show_ui(ui, |ui| {
                        for c in Cardinality::ALL {
                            ui.selectable_value(&mut modal.cardinality, c, c.label());
                        }
                    });

                // Check if the selected columns actually share matching values
                if let (Some(lt), Some(rt)) = (
                    loaded_tables.iter().find(|t| t.name == modal.from_table),
                    loaded_tables.iter().find(|t| t.name == modal.to_table),
                ) {
                    if let (Some(li), Some(ri)) = (
                        lt.column_index(&modal.from_col),
                        rt.column_index(&modal.to_col),
                    ) {
                        let right_set: std::collections::HashSet<String> = rt.columns[ri]
                            .values
                            .iter()
                            .filter(|v| !v.is_null())
                            .map(|v| v.display())
                            .collect();
                        let matches = lt.columns[li]
                            .values
                            .iter()
                            .filter(|v| !v.is_null() && right_set.contains(&v.display()))
                            .count();
                        if matches == 0 {
                            ui.colored_label(
                                warn_color(ui),
                                "Advertencia: no hay relación (0 valores coincidentes) entre estas columnas.",
                            );
                        } else {
                            ui.colored_label(
                                ok_color(ui),
                                format!("OK: {matches} coincidencias encontradas entre columnas."),
                            );
                        }
                    }
                }

                ui.separator();
                let valid = modal.from_table != modal.to_table
                    && !modal.from_col.is_empty()
                    && !modal.to_col.is_empty();
                let btn_label = if modal.editing_index.is_some() {
                    "Guardar"
                } else {
                    "Crear"
                };
                ui.horizontal(|ui| {
                    if ui.add_enabled(valid, egui::Button::new(btn_label)).clicked() {
                        let rel = Relationship {
                            from_table: modal.from_table.clone(),
                            from_col: modal.from_col.clone(),
                            to_table: modal.to_table.clone(),
                            to_col: modal.to_col.clone(),
                            cardinality: modal.cardinality,
                        };
                        if let Some(idx) = modal.editing_index {
                            if idx < state.relationships.len() {
                                state.relationships[idx] = rel;
                            }
                        } else {
                            state.relationships.push(rel);
                        }
                        keep_open = false;
                    }
                    if ui.button("Cancelar").clicked() {
                        keep_open = false;
                    }
                });
            });

        if keep_open {
            state.new_rel_modal = Some(modal);
        }
    }

    action
}

fn warn_color(ui: &egui::Ui) -> egui::Color32 {
    if ui.visuals().dark_mode {
        egui::Color32::from_rgb(250, 204, 21)
    } else {
        egui::Color32::from_rgb(165, 90, 0)
    }
}

fn ok_color(ui: &egui::Ui) -> egui::Color32 {
    if ui.visuals().dark_mode {
        egui::Color32::from_rgb(100, 210, 130)
    } else {
        egui::Color32::from_rgb(21, 128, 61)
    }
}

fn connection_points(a: egui::Rect, b: egui::Rect) -> (egui::Pos2, egui::Pos2) {
    let ca = a.center();
    let cb = b.center();
    let dx = cb.x - ca.x;
    let dy = cb.y - ca.y;
    if dx.abs() > dy.abs() {
        if dx > 0.0 {
            (egui::pos2(a.max.x, ca.y), egui::pos2(b.min.x, cb.y))
        } else {
            (egui::pos2(a.min.x, ca.y), egui::pos2(b.max.x, cb.y))
        }
    } else if dy > 0.0 {
        (egui::pos2(ca.x, a.max.y), egui::pos2(cb.x, b.min.y))
    } else {
        (egui::pos2(ca.x, a.min.y), egui::pos2(cb.x, b.max.y))
    }
}

fn draw_badge(painter: &egui::Painter, pos: egui::Pos2, text: &str) {
    painter.circle_filled(pos, 8.0, egui::Color32::from_rgb(35, 38, 45));
    painter.circle_stroke(
        pos,
        8.0,
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(242, 200, 17)),
    );
    painter.text(
        pos,
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::monospace(10.0),
        egui::Color32::from_rgb(242, 200, 17),
    );
}
