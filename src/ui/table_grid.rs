//! Virtualized table grid using egui_extras::TableBuilder.

use crate::data::table::Table;
use crate::data::value::{DataType, Value};
use eframe::egui;
use egui_extras::{Column, TableBuilder};

pub enum GridAction {
    SelectColumn(String),
    ChangeType(String, DataType),
    Sort(String, bool),
    RemoveColumn(String),
    DuplicateColumn(String),
    RenameColumn(String),
    FilterColumn(String),
}

pub fn render_table_grid(
    ui: &mut egui::Ui,
    table: &Table,
    selected_col: Option<&str>,
    interactive_headers: bool,
) -> Option<GridAction> {
    if table.column_count() == 0 {
        ui.centered_and_justified(|ui| {
            ui.weak("La tabla no tiene columnas.");
        });
        return None;
    }

    let mut action: Option<GridAction> = None;
    let row_count = table.row_count();
    let available_h = ui.available_height().max(120.0);

    egui::ScrollArea::horizontal()
        .id_salt("grid_h_scroll")
        .show(ui, |ui| {
            let mut builder = TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .min_scrolled_height(available_h)
                .max_scroll_height(available_h)
                .column(Column::initial(44.0).at_least(36.0)); // Row index column

            for _ in 0..table.column_count() {
                builder = builder.column(Column::initial(140.0).at_least(70.0).clip(true));
            }

            builder
                .header(26.0, |mut header| {
                    header.col(|ui| {
                        ui.weak("#");
                    });
                    for col in &table.columns {
                        let is_sel = selected_col == Some(col.name.as_str());
                        header.col(|ui| {
                            if is_sel {
                                ui.painter().rect_filled(
                                    ui.max_rect(),
                                    2.0,
                                    egui::Color32::from_rgba_unmultiplied(242, 200, 17, 45),
                                );
                            }
                            ui.horizontal(|ui| {
                                if interactive_headers {
                                    // Type badge button with popup menu
                                    let badge = egui::RichText::new(col.dtype.icon())
                                        .monospace()
                                        .size(10.5)
                                        .color(egui::Color32::from_rgb(80, 150, 230));
                                    let resp = ui.small_button(badge).on_hover_text(format!(
                                        "Tipo: {} (clic para cambiar)",
                                        col.dtype.label()
                                    ));
                                    resp.context_menu(|ui| {
                                        ui.label(egui::RichText::new("Cambiar tipo").strong());
                                        ui.separator();
                                        for dt in DataType::ALL {
                                            if ui
                                                .selectable_label(
                                                    col.dtype == dt,
                                                    format!("{}  {}", dt.icon(), dt.label()),
                                                )
                                                .clicked()
                                            {
                                                action = Some(GridAction::ChangeType(
                                                    col.name.clone(),
                                                    dt,
                                                ));
                                                ui.close_menu();
                                            }
                                        }
                                    });
                                    if resp.clicked() {
                                        // Cycle or open menu via right-click; also select column
                                        action = Some(GridAction::SelectColumn(col.name.clone()));
                                    }
                                } else {
                                    ui.label(
                                        egui::RichText::new(col.dtype.icon())
                                            .monospace()
                                            .size(10.5)
                                            .color(egui::Color32::from_rgb(120, 140, 170)),
                                    );
                                }

                                let name_resp = ui.selectable_label(
                                    is_sel,
                                    egui::RichText::new(&col.name).strong(),
                                );
                                if name_resp.clicked() {
                                    action = Some(GridAction::SelectColumn(col.name.clone()));
                                }
                                if interactive_headers {
                                    name_resp.context_menu(|ui| {
                                        if ui.button("Ordenar ascendente").clicked() {
                                            action = Some(GridAction::Sort(col.name.clone(), false));
                                            ui.close_menu();
                                        }
                                        if ui.button("Ordenar descendente").clicked() {
                                            action = Some(GridAction::Sort(col.name.clone(), true));
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui.button("Filtrar filas...").clicked() {
                                            action = Some(GridAction::FilterColumn(col.name.clone()));
                                            ui.close_menu();
                                        }
                                        if ui.button("Cambiar nombre...").clicked() {
                                            action = Some(GridAction::RenameColumn(col.name.clone()));
                                            ui.close_menu();
                                        }
                                        if ui.button("Duplicar columna").clicked() {
                                            action =
                                                Some(GridAction::DuplicateColumn(col.name.clone()));
                                            ui.close_menu();
                                        }
                                        if ui.button("Quitar columna").clicked() {
                                            action = Some(GridAction::RemoveColumn(col.name.clone()));
                                            ui.close_menu();
                                        }
                                    });
                                }
                            });
                        });
                    }
                })
                .body(|body| {
                    body.rows(22.0, row_count, |mut row| {
                        let r = row.index();
                        row.col(|ui| {
                            ui.weak(format!("{}", r + 1));
                        });
                        for col in &table.columns {
                            let val = &col.values[r];
                            row.col(|ui| {
                                render_cell(ui, val);
                            });
                        }
                    });
                });
        });

    action
}

fn render_cell(ui: &mut egui::Ui, val: &Value) {
    match val {
        Value::Null => {
            ui.label(
                egui::RichText::new("null")
                    .italics()
                    .color(egui::Color32::from_gray(130)),
            );
        }
        Value::Error(msg) => {
            ui.colored_label(if ui.visuals().dark_mode { egui::Color32::LIGHT_RED } else { egui::Color32::from_rgb(185, 28, 28) }, "Error")
                .on_hover_text(msg.as_ref());
        }
        Value::Int(_) | Value::Float(_) => {
            ui.label(
                egui::RichText::new(val.display())
                    .color(egui::Color32::from_rgb(130, 200, 255)),
            );
        }
        Value::Bool(b) => {
            ui.label(
                egui::RichText::new(if *b { "TRUE" } else { "FALSE" })
                    .monospace()
                    .color(egui::Color32::from_rgb(180, 220, 140)),
            );
        }
        Value::Date(_) | Value::DateTime(_) => {
            ui.label(
                egui::RichText::new(val.display())
                    .color(egui::Color32::from_rgb(240, 205, 130)),
            );
        }
        Value::Text(s) => {
            ui.label(s.as_ref());
        }
    }
}
