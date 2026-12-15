//! Renders Power BI visual containers on the Report Canvas, using real data
//! from `loaded_tables` when bound (including cross-filtering from slicers),
//! or clean previews for `.pbix` metadata-only reports.

use crate::data::dax::{eval_dax, parse_dax, DaxContext, Measure};
use crate::data::table::{Relationship, Table};
use crate::data::value::{format_float, Value};
use crate::pbix::{AggFunc, VisualContainer};
use eframe::egui;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f32::consts::TAU;

pub type ActiveFilters = HashMap<String, HashSet<String>>;

const PALETTE: [egui::Color32; 6] = [
    egui::Color32::from_rgb(17, 141, 255),
    egui::Color32::from_rgb(18, 35, 158),
    egui::Color32::from_rgb(230, 108, 55),
    egui::Color32::from_rgb(107, 0, 123),
    egui::Color32::from_rgb(224, 68, 167),
    egui::Color32::from_rgb(116, 78, 194),
];

pub struct VisualCatalogItem {
    pub vtype: &'static str,
    pub short_label: &'static str,
    pub full_name: &'static str,
}

pub const VISUAL_CATALOG: &[VisualCatalogItem] = &[
    VisualCatalogItem { vtype: "clusteredColumnChart", short_label: "📊 Columnas", full_name: "Gráfico de columnas agrupadas" },
    VisualCatalogItem { vtype: "barChart", short_label: "📉 Barras", full_name: "Gráfico de barras" },
    VisualCatalogItem { vtype: "lineChart", short_label: "📈 Líneas", full_name: "Gráfico de líneas" },
    VisualCatalogItem { vtype: "areaChart", short_label: "⛰ Área", full_name: "Gráfico de áreas" },
    VisualCatalogItem { vtype: "pieChart", short_label: "🥧 Circular", full_name: "Gráfico circular" },
    VisualCatalogItem { vtype: "donutChart", short_label: "🍩 Anillos", full_name: "Gráfico de anillos" },
    VisualCatalogItem { vtype: "scatterChart", short_label: "🔵 Dispersión", full_name: "Gráfico de dispersión" },
    VisualCatalogItem { vtype: "gauge", short_label: "⏱ Medidor", full_name: "Medidor (Gauge)" },
    VisualCatalogItem { vtype: "card", short_label: "🔢 Tarjeta", full_name: "Tarjeta KPI" },
    VisualCatalogItem { vtype: "multiRowCard", short_label: "📇 Multi-tarjeta", full_name: "Tarjeta de varias filas" },
    VisualCatalogItem { vtype: "tableEx", short_label: "📋 Tabla", full_name: "Tabla" },
    VisualCatalogItem { vtype: "matrix", short_label: "⊞ Matriz", full_name: "Matriz (Tabla dinámica)" },
    VisualCatalogItem { vtype: "slicer", short_label: "🎛 Segmentación", full_name: "Segmentación de datos" },
    VisualCatalogItem { vtype: "filledMap", short_label: "🗺 Mapa", full_name: "Mapa coroplético / burbujas" },
];

pub fn draw_visual(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    visual: &VisualContainer,
    is_selected: bool,
    scale: f32,
    loaded_tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &mut ActiveFilters,
) {
    // Card background & border
    painter.rect_filled(rect, 4.0, egui::Color32::WHITE);
    let stroke = if is_selected {
        egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(242, 200, 17))
    } else {
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(218, 222, 228))
    };
    painter.rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);

    // Resize handle on bottom-right corner
    let handle_color = if is_selected {
        egui::Color32::from_rgb(242, 200, 17)
    } else {
        egui::Color32::from_rgb(195, 200, 208)
    };
    let h_rect = egui::Rect::from_min_max(
        rect.max - egui::vec2(12.0, 12.0),
        rect.max,
    );
    painter.rect_filled(h_rect, 2.0, handle_color);

    let mut top_pad = 8.0;
    if visual.format.show_title {
        let title = visual.title.as_deref().unwrap_or(&visual.visual_type);
        let font_size = (13.0 * scale).clamp(9.0, 15.0);
        painter.text(
            rect.min + egui::vec2(8.0, 6.0),
            egui::Align2::LEFT_TOP,
            title,
            egui::FontId::proportional(font_size),
            egui::Color32::from_rgb(35, 39, 46),
        );
        top_pad = 26.0 * scale.max(0.75);
    }

    let body = egui::Rect::from_min_max(
        egui::pos2(rect.min.x + 10.0, rect.min.y + top_pad),
        egui::pos2(rect.max.x - 10.0, rect.max.y - 8.0),
    );
    if body.height() <= 16.0 || body.width() <= 20.0 {
        return;
    }

    let accent = egui::Color32::from_rgb(
        visual.format.accent_color[0],
        visual.format.accent_color[1],
        visual.format.accent_color[2],
    );

    match visual.visual_type.as_str() {
        "card" => draw_card(painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent),
        "multiRowCard" => draw_multi_card(painter, body, visual, scale, loaded_tables, relationships, filters, accent),
        "clusteredColumnChart" | "columnChart" => {
            draw_column_chart(painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent);
        }
        "barChart" | "clusteredBarChart" => {
            draw_bar_chart(painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent);
        }
        "lineChart" | "areaChart" => {
            let filled = visual.visual_type == "areaChart";
            draw_line_chart(painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent, filled);
        }
        "pieChart" | "donutChart" => {
            let donut = visual.visual_type == "donutChart";
            draw_pie_chart(painter, body, visual, scale, loaded_tables, measures, relationships, filters, donut);
        }
        "gauge" => draw_gauge(painter, body, visual, scale, loaded_tables, relationships, filters, accent),
        "scatterChart" => draw_scatter(painter, body, visual, scale, loaded_tables, relationships, filters, accent),
        "tableEx" | "matrix" => draw_table(painter, body, visual, scale, loaded_tables, measures, relationships, filters),
        "slicer" => draw_slicer(ui, painter, body, visual, scale, loaded_tables, filters, accent),
        "filledMap" | "map" => draw_map(painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent),
        _ => {
            let summary = if visual.fields.is_empty() {
                "Sin campos".to_string()
            } else {
                visual.fields.join(", ")
            };
            painter.text(
                body.center(),
                egui::Align2::CENTER_CENTER,
                summary,
                egui::FontId::proportional((11.0 * scale).clamp(8.0, 13.0)),
                egui::Color32::from_rgb(110, 118, 129),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Data resolution helpers (real data from loaded_tables + cross-filtering)
// ---------------------------------------------------------------------------

fn resolve_col<'a>(tables: &'a [Table], qref: &str) -> Option<(&'a Table, usize)> {
    let (tname, cname) = qref.split_once('.')?;
    let t = tables.iter().find(|t| t.name == tname)?;
    let ci = t.column_index(cname)?;
    Some((t, ci))
}

fn direct_filtered_rows(table: &Table, filters: &ActiveFilters) -> Vec<usize> {
    let mut active_cols: Vec<(usize, &HashSet<String>)> = Vec::new();
    for (qref, allowed) in filters {
        if allowed.is_empty() {
            continue;
        }
        if let Some((tname, cname)) = qref.split_once('.') {
            if tname == table.name {
                if let Some(ci) = table.column_index(cname) {
                    active_cols.push((ci, allowed));
                }
            }
        }
    }
    if active_cols.is_empty() {
        return (0..table.row_count()).collect();
    }
    (0..table.row_count())
        .filter(|&r| {
            active_cols
                .iter()
                .all(|(ci, allowed)| allowed.contains(&table.columns[*ci].values[r].display()))
        })
        .collect()
}

fn filtered_row_indices(
    table: &Table,
    all_tables: &[Table],
    relationships: &[Relationship],
    filters: &ActiveFilters,
) -> Vec<usize> {
    if relationships.is_empty() || filters.values().all(|s| s.is_empty()) {
        return direct_filtered_rows(table, filters);
    }

    let mut map: HashMap<&str, Vec<usize>> = all_tables
        .iter()
        .map(|t| (t.name.as_str(), direct_filtered_rows(t, filters)))
        .collect();

    // Propagate filters across relationships (bidirectional fixpoint)
    for _ in 0..all_tables.len().max(1) {
        let mut changed = false;
        for rel in relationships {
            let Some(t_from) = all_tables.iter().find(|t| t.name == rel.from_table) else {
                continue;
            };
            let Some(t_to) = all_tables.iter().find(|t| t.name == rel.to_table) else {
                continue;
            };
            let (Some(ci_from), Some(ci_to)) = (
                t_from.column_index(&rel.from_col),
                t_to.column_index(&rel.to_col),
            ) else {
                continue;
            };

            let from_rows = map.get(t_from.name.as_str()).cloned().unwrap_or_default();
            let to_rows = map.get(t_to.name.as_str()).cloned().unwrap_or_default();

            if to_rows.len() < t_to.row_count() {
                let allowed_to: HashSet<String> = to_rows
                    .iter()
                    .map(|&r| t_to.columns[ci_to].values[r].display())
                    .collect();
                let new_from: Vec<usize> = from_rows
                    .iter()
                    .copied()
                    .filter(|&r| allowed_to.contains(&t_from.columns[ci_from].values[r].display()))
                    .collect();
                if new_from.len() < from_rows.len() {
                    map.insert(t_from.name.as_str(), new_from);
                    changed = true;
                }
            }

            let from_rows = map.get(t_from.name.as_str()).cloned().unwrap_or_default();
            if from_rows.len() < t_from.row_count() {
                let allowed_from: HashSet<String> = from_rows
                    .iter()
                    .map(|&r| t_from.columns[ci_from].values[r].display())
                    .collect();
                let new_to: Vec<usize> = to_rows
                    .iter()
                    .copied()
                    .filter(|&r| allowed_from.contains(&t_to.columns[ci_to].values[r].display()))
                    .collect();
                if new_to.len() < to_rows.len() {
                    map.insert(t_to.name.as_str(), new_to);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    map.remove(table.name.as_str())
        .unwrap_or_else(|| direct_filtered_rows(table, filters))
}

fn aggregate_values(vals: &[&Value], func: AggFunc) -> f64 {
    match func {
        AggFunc::Count => vals.iter().filter(|v| !v.is_null()).count() as f64,
        AggFunc::Sum => vals.iter().filter_map(|v| v.as_f64()).sum(),
        AggFunc::Average => {
            let nums: Vec<f64> = vals.iter().filter_map(|v| v.as_f64()).collect();
            if nums.is_empty() { 0.0 } else { nums.iter().sum::<f64>() / nums.len() as f64 }
        }
        AggFunc::Min => vals
            .iter()
            .filter_map(|v| v.as_f64())
            .fold(f64::INFINITY, f64::min)
            .max(0.0),
        AggFunc::Max => vals
            .iter()
            .filter_map(|v| v.as_f64())
            .fold(f64::NEG_INFINITY, f64::max)
            .max(0.0),
    }
}

fn find_measure<'a>(measures: &'a [Measure], qref: &str) -> Option<&'a Measure> {
    if let Some((t, n)) = qref.split_once('.') {
        measures.iter().find(|m| m.table == t && m.name == n)
    } else {
        measures.iter().find(|m| m.name == qref)
    }
}

fn eval_measure_for_filters(
    measure: &Measure,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &ActiveFilters,
    override_table_rows: Option<(&str, &[usize])>,
) -> Option<f64> {
    let parsed = parse_dax(&measure.expression).ok()?;
    let mut rfs: Vec<(String, Vec<usize>)> = tables
        .iter()
        .map(|t| (t.name.clone(), filtered_row_indices(t, tables, relationships, filters)))
        .collect();
    if let Some((ot, orows)) = override_table_rows {
        if let Some((_, slot)) = rfs.iter_mut().find(|(n, _)| n == ot) {
            *slot = orows.to_vec();
        }
    }
    let borrowed: Vec<(&str, Vec<usize>)> = rfs.iter().map(|(n, r)| (n.as_str(), r.clone())).collect();
    let ctx = DaxContext {
        tables,
        measures,
        relationships,
        row_ctx: None,
        row_filters: &borrowed,
    };
    eval_dax(&parsed, &ctx).ok()?.as_f64()
}

fn compute_series(
    visual: &VisualContainer,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &ActiveFilters,
) -> Option<Vec<(String, f64)>> {
    let x_ref = visual
        .bindings
        .x_axis
        .as_deref()
        .or_else(|| visual.bindings.rows.first().map(String::as_str))?;
    let (t, x_idx) = resolve_col(tables, x_ref)?;
    let rows = filtered_row_indices(t, tables, relationships, filters);

    let y_binding = visual.bindings.y_axis.first();
    if let Some((yr, _)) = y_binding {
        if let Some(m) = find_measure(measures, yr) {
            let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            for r in rows {
                let key = t.columns[x_idx].values[r].display();
                groups.entry(key).or_default().push(r);
            }
            let mut out: Vec<(String, f64)> = groups
                .into_iter()
                .map(|(k, r_idx)| {
                    let v = eval_measure_for_filters(
                        m,
                        tables,
                        measures,
                        relationships,
                        filters,
                        Some((&t.name, &r_idx)),
                    )
                    .unwrap_or(0.0);
                    (k, v)
                })
                .collect();
            out.truncate(12);
            return Some(out);
        }
    }

    let y_info = y_binding.and_then(|(yr, func)| {
        resolve_col(tables, yr).and_then(|(yt, yi)| {
            if yt.name == t.name {
                Some((yi, *func))
            } else {
                None
            }
        })
    });

    let mut groups: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for r in rows {
        let key = t.columns[x_idx].values[r].display();
        let val = match y_info {
            Some((yi, _)) => &t.columns[yi].values[r],
            None => &t.columns[x_idx].values[r],
        };
        groups.entry(key).or_default().push(val);
    }

    let func = y_info.map(|(_, f)| f).unwrap_or(AggFunc::Count);
    let mut out: Vec<(String, f64)> = groups
        .into_iter()
        .map(|(k, vals)| (k, aggregate_values(&vals, func)))
        .collect();
    out.truncate(12);
    Some(out)
}

fn sample_series() -> Vec<(String, f64)> {
    vec![
        ("Ene".into(), 42.0),
        ("Feb".into(), 68.0),
        ("Mar".into(), 55.0),
        ("Abr".into(), 84.0),
        ("May".into(), 61.0),
    ]
}

// ---------------------------------------------------------------------------
// Individual visual drawers
// ---------------------------------------------------------------------------

fn draw_card(
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &ActiveFilters,
    accent: egui::Color32,
) {
    let (val_text, sub_text) = if let Some((y_ref, func)) = visual.bindings.y_axis.first() {
        if let Some(m) = find_measure(measures, y_ref) {
            let res = eval_measure_for_filters(m, tables, measures, relationships, filters, None).unwrap_or(0.0);
            (format_float(res), format!("📐 {}", m.name))
        } else if let Some((t, ci)) = resolve_col(tables, y_ref) {
            let rows = filtered_row_indices(t, tables, relationships, filters);
            let vals: Vec<&Value> = rows.iter().map(|&r| &t.columns[ci].values[r]).collect();
            let res = aggregate_values(&vals, *func);
            (format_float(res), format!("{} ({})", func.label(), y_ref))
        } else {
            ("123.4K".into(), y_ref.clone())
        }
    } else {
        ("—".into(), "Asigna un campo en Eje Y / Valores".into())
    };

    painter.text(
        body.center() - egui::vec2(0.0, 6.0),
        egui::Align2::CENTER_CENTER,
        val_text,
        egui::FontId::proportional((26.0 * scale).clamp(13.0, 34.0)),
        accent,
    );
    painter.text(
        egui::pos2(body.center().x, body.max.y - 6.0),
        egui::Align2::CENTER_BOTTOM,
        sub_text,
        egui::FontId::proportional((10.0 * scale).clamp(8.0, 12.0)),
        egui::Color32::from_rgb(120, 128, 140),
    );
}

fn draw_multi_card(
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    relationships: &[Relationship],
    filters: &ActiveFilters,
    accent: egui::Color32,
) {
    let items: Vec<(String, String)> = if !visual.bindings.y_axis.is_empty() {
        visual
            .bindings
            .y_axis
            .iter()
            .map(|(y_ref, func)| {
                if let Some((t, ci)) = resolve_col(tables, y_ref) {
                    let rows = filtered_row_indices(t, tables, relationships, filters);
                    let vals: Vec<&Value> = rows.iter().map(|&r| &t.columns[ci].values[r]).collect();
                    (y_ref.clone(), format_float(aggregate_values(&vals, *func)))
                } else {
                    (y_ref.clone(), "42.5K".into())
                }
            })
            .collect()
    } else {
        vec![("Ventas".into(), "120.4K".into()), ("Unidades".into(), "3,410".into())]
    };

    let n = items.len().max(1) as f32;
    let cell_w = body.width() / n;
    for (i, (label, val)) in items.iter().enumerate() {
        let x0 = body.min.x + i as f32 * cell_w;
        painter.line_segment(
            [egui::pos2(x0, body.min.y + 4.0), egui::pos2(x0, body.max.y - 4.0)],
            egui::Stroke::new(2.0_f32, accent),
        );
        painter.text(
            egui::pos2(x0 + 8.0, body.min.y + 8.0),
            egui::Align2::LEFT_TOP,
            val,
            egui::FontId::proportional((16.0 * scale).clamp(10.0, 20.0)),
            egui::Color32::from_rgb(35, 39, 46),
        );
        painter.text(
            egui::pos2(x0 + 8.0, body.min.y + 28.0 * scale.max(0.8)),
            egui::Align2::LEFT_TOP,
            label,
            egui::FontId::proportional((10.0 * scale).clamp(8.0, 12.0)),
            egui::Color32::from_gray(120),
        );
    }
}

fn draw_column_chart(
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &ActiveFilters,
    accent: egui::Color32,
) {
    let data = compute_series(visual, tables, measures, relationships, filters).unwrap_or_else(sample_series);
    if data.is_empty() {
        return;
    }
    let label_h = 18.0;
    let plot = egui::Rect::from_min_max(body.min, egui::pos2(body.max.x, body.max.y - label_h));
    let max_v = data.iter().map(|(_, v)| *v).fold(1.0_f64, f64::max).max(1.0);
    let slot_w = plot.width() / data.len() as f32;
    let bar_w = (slot_w * 0.62).max(6.0);

    for (i, (lbl, val)) in data.iter().enumerate() {
        let cx = plot.min.x + (i as f32 + 0.5) * slot_w;
        let bh = ((val / max_v) as f32) * (plot.height() - 14.0).max(4.0);
        let b_rect = egui::Rect::from_min_max(
            egui::pos2(cx - bar_w * 0.5, plot.max.y - bh),
            egui::pos2(cx + bar_w * 0.5, plot.max.y),
        );
        painter.rect_filled(b_rect, 2.0, accent);

        if visual.format.show_labels {
            painter.text(
                egui::pos2(cx, b_rect.min.y - 2.0),
                egui::Align2::CENTER_BOTTOM,
                format_float(*val),
                egui::FontId::proportional((9.5 * scale).clamp(7.5, 11.0)),
                egui::Color32::from_gray(90),
            );
        }
        painter.text(
            egui::pos2(cx, body.max.y),
            egui::Align2::CENTER_BOTTOM,
            truncate(lbl, 9),
            egui::FontId::proportional((9.5 * scale).clamp(7.5, 11.0)),
            egui::Color32::from_gray(100),
        );
    }
}

fn draw_bar_chart(
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &ActiveFilters,
    accent: egui::Color32,
) {
    let data = compute_series(visual, tables, measures, relationships, filters).unwrap_or_else(sample_series);
    if data.is_empty() {
        return;
    }
    let lbl_w = (body.width() * 0.25).clamp(40.0, 95.0);
    let plot = egui::Rect::from_min_max(egui::pos2(body.min.x + lbl_w, body.min.y), body.max);
    let max_v = data.iter().map(|(_, v)| *v).fold(1.0_f64, f64::max).max(1.0);
    let slot_h = plot.height() / data.len() as f32;
    let bar_h = (slot_h * 0.6).max(6.0);

    for (i, (lbl, val)) in data.iter().enumerate() {
        let cy = plot.min.y + (i as f32 + 0.5) * slot_h;
        let bw = ((val / max_v) as f32) * (plot.width() - 32.0).max(4.0);
        let b_rect = egui::Rect::from_min_max(
            egui::pos2(plot.min.x, cy - bar_h * 0.5),
            egui::pos2(plot.min.x + bw, cy + bar_h * 0.5),
        );
        painter.rect_filled(b_rect, 2.0, accent);
        painter.text(
            egui::pos2(plot.min.x - 4.0, cy),
            egui::Align2::RIGHT_CENTER,
            truncate(lbl, 11),
            egui::FontId::proportional((9.5 * scale).clamp(7.5, 11.0)),
            egui::Color32::from_gray(90),
        );
        if visual.format.show_labels {
            painter.text(
                egui::pos2(b_rect.max.x + 4.0, cy),
                egui::Align2::LEFT_CENTER,
                format_float(*val),
                egui::FontId::proportional((9.5 * scale).clamp(7.5, 11.0)),
                egui::Color32::from_gray(90),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_line_chart(
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &ActiveFilters,
    accent: egui::Color32,
    filled: bool,
) {
    let data = compute_series(visual, tables, measures, relationships, filters).unwrap_or_else(sample_series);
    if data.len() < 2 {
        return;
    }
    let label_h = 18.0;
    let plot = egui::Rect::from_min_max(body.min, egui::pos2(body.max.x, body.max.y - label_h));
    let max_v = data.iter().map(|(_, v)| *v).fold(1.0_f64, f64::max).max(1.0);
    let step_x = plot.width() / (data.len() - 1) as f32;

    let pts: Vec<egui::Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, (_, val))| {
            let x = plot.min.x + i as f32 * step_x;
            let y = plot.max.y - ((val / max_v) as f32) * (plot.height() - 12.0).max(4.0);
            egui::pos2(x, y)
        })
        .collect();

    if filled {
        let fill_col = egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 65);
        for w in pts.windows(2) {
            let poly = vec![
                w[0],
                w[1],
                egui::pos2(w[1].x, plot.max.y),
                egui::pos2(w[0].x, plot.max.y),
            ];
            painter.add(egui::Shape::convex_polygon(poly, fill_col, egui::Stroke::NONE));
        }
    }

    for w in pts.windows(2) {
        painter.line_segment([w[0], w[1]], egui::Stroke::new(2.2_f32, accent));
    }
    for (i, p) in pts.iter().enumerate() {
        painter.circle_filled(*p, 3.5, accent);
        painter.text(
            egui::pos2(p.x, body.max.y),
            egui::Align2::CENTER_BOTTOM,
            truncate(&data[i].0, 7),
            egui::FontId::proportional((9.0 * scale).clamp(7.5, 11.0)),
            egui::Color32::from_gray(100),
        );
    }
}

fn draw_pie_chart(
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &ActiveFilters,
    donut: bool,
) {
    let data = compute_series(visual, tables, measures, relationships, filters).unwrap_or_else(sample_series);
    let total: f64 = data.iter().map(|(_, v)| (*v).max(0.0)).sum();
    if total <= 0.0 {
        return;
    }

    let radius = (body.height().min(body.width() * 0.6) * 0.45).max(16.0);
    let center = egui::pos2(body.min.x + radius + 12.0, body.center().y);
    let mut angle = -TAU * 0.25;

    for (i, (lbl, val)) in data.iter().enumerate() {
        let frac = ((*val).max(0.0) / total) as f32;
        let sweep = frac * TAU;
        let color = PALETTE[i % PALETTE.len()];
        let segs = ((sweep * 24.0) as usize).max(3);
        let mut poly = vec![center];
        for s in 0..=segs {
            let a = angle + sweep * (s as f32 / segs as f32);
            poly.push(center + egui::vec2(a.cos(), a.sin()) * radius);
        }
        painter.add(egui::Shape::convex_polygon(poly, color, egui::Stroke::NONE));
        angle += sweep;

        // Legend item on the right
        let ly = body.min.y + 6.0 + i as f32 * 16.0;
        if ly + 12.0 < body.max.y {
            let lx = center.x + radius + 16.0;
            if lx + 30.0 < body.max.x {
                painter.rect_filled(
                    egui::Rect::from_min_size(egui::pos2(lx, ly + 2.0), egui::vec2(8.0, 8.0)),
                    2.0,
                    color,
                );
                painter.text(
                    egui::pos2(lx + 12.0, ly),
                    egui::Align2::LEFT_TOP,
                    format!("{} ({:.0}%)", truncate(lbl, 10), frac * 100.0),
                    egui::FontId::proportional((10.0 * scale).clamp(8.0, 11.5)),
                    egui::Color32::from_gray(70),
                );
            }
        }
    }

    if donut {
        painter.circle_filled(center, radius * 0.52, egui::Color32::WHITE);
    }
}

fn draw_gauge(
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    relationships: &[Relationship],
    filters: &ActiveFilters,
    accent: egui::Color32,
) {
    let val = visual
        .bindings
        .y_axis
        .first()
        .and_then(|(yr, func)| {
            resolve_col(tables, yr).map(|(t, ci)| {
                let rows = filtered_row_indices(t, tables, relationships, filters);
                let vals: Vec<&Value> = rows.iter().map(|&r| &t.columns[ci].values[r]).collect();
                aggregate_values(&vals, *func)
            })
        })
        .unwrap_or(68.0);

    let radius = (body.height().min(body.width() * 0.5) * 0.78).max(18.0);
    let center = egui::pos2(body.center().x, body.max.y - 18.0);
    let steps = 28;
    let pct = ((val % 100.0) / 100.0).clamp(0.05, 1.0) as f32;

    for i in 0..steps {
        let a0 = std::f32::consts::PI + (i as f32 / steps as f32) * std::f32::consts::PI;
        let a1 = std::f32::consts::PI + ((i + 1) as f32 / steps as f32) * std::f32::consts::PI;
        let col = if (i as f32 / steps as f32) <= pct {
            accent
        } else {
            egui::Color32::from_gray(225)
        };
        painter.line_segment(
            [
                center + egui::vec2(a0.cos(), a0.sin()) * radius,
                center + egui::vec2(a1.cos(), a1.sin()) * radius,
            ],
            egui::Stroke::new(10.0 * scale.clamp(0.6, 1.2), col),
        );
    }

    painter.text(
        center - egui::vec2(0.0, radius * 0.25),
        egui::Align2::CENTER_CENTER,
        format_float(val),
        egui::FontId::proportional((18.0 * scale).clamp(11.0, 24.0)),
        egui::Color32::from_rgb(35, 39, 46),
    );
}

fn draw_scatter(
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    _scale: f32,
    tables: &[Table],
    relationships: &[Relationship],
    filters: &ActiveFilters,
    accent: egui::Color32,
) {
    painter.line_segment([body.left_bottom(), body.right_bottom()], egui::Stroke::new(1.0_f32, egui::Color32::from_gray(180)));
    painter.line_segment([body.left_top(), body.left_bottom()], egui::Stroke::new(1.0_f32, egui::Color32::from_gray(180)));

    let pts: Vec<(f64, f64)> = if let (Some(xr), Some((yr, _))) =
        (visual.bindings.x_axis.as_deref(), visual.bindings.y_axis.first())
    {
        if let (Some((tx, xi)), Some((ty, yi))) = (resolve_col(tables, xr), resolve_col(tables, yr)) {
            if tx.name == ty.name {
                filtered_row_indices(tx, tables, relationships, filters)
                    .into_iter()
                    .take(80)
                    .filter_map(|r| Some((tx.columns[xi].values[r].as_f64()?, ty.columns[yi].values[r].as_f64()?)))
                    .collect()
            } else {
                vec![]
            }
        } else {
            vec![]
        }
    } else {
        vec![(10.0, 20.0), (25.0, 45.0), (40.0, 35.0), (65.0, 75.0), (80.0, 60.0), (50.0, 82.0)]
    };

    if pts.is_empty() {
        return;
    }
    let max_x = pts.iter().map(|p| p.0).fold(1.0_f64, f64::max).max(1.0);
    let max_y = pts.iter().map(|p| p.1).fold(1.0_f64, f64::max).max(1.0);
    for (x, y) in pts {
        let px = body.min.x + 8.0 + ((x / max_x) as f32) * (body.width() - 16.0);
        let py = body.max.y - 8.0 - ((y / max_y) as f32) * (body.height() - 16.0);
        painter.circle_filled(egui::pos2(px, py), 4.0, accent);
    }
}

fn draw_table(
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &ActiveFilters,
) {
    let mut cols: Vec<String> = Vec::new();
    let push_unique = |cols: &mut Vec<String>, s: &str| {
        if !cols.iter().any(|c| c == s) {
            cols.push(s.to_string());
        }
    };
    if let Some(x) = &visual.bindings.x_axis {
        push_unique(&mut cols, x);
    }
    for r in &visual.bindings.rows {
        push_unique(&mut cols, r);
    }
    for c in &visual.bindings.columns {
        push_unique(&mut cols, c);
    }
    for (y, _) in &visual.bindings.y_axis {
        push_unique(&mut cols, y);
    }
    if cols.is_empty() {
        for f in &visual.fields {
            push_unique(&mut cols, f);
        }
    }
    if cols.is_empty() {
        painter.text(
            body.center(),
            egui::Align2::CENTER_CENTER,
            "Asigna campos en Eje X, Eje Y, Filas o Columnas",
            egui::FontId::proportional(11.5),
            egui::Color32::from_gray(130),
        );
        return;
    }

    let font = egui::FontId::proportional((11.0 * scale).clamp(9.0, 13.0));
    let col_w = (body.width() / cols.len() as f32).max(36.0);
    let max_chars = ((col_w - 8.0) / 6.3).floor().max(6.0) as usize;

    // Header row
    for (ci, c) in cols.iter().enumerate() {
        let label = c.split('.').last().unwrap_or(c);
        painter.text(
            egui::pos2(body.min.x + ci as f32 * col_w + 4.0, body.min.y + 2.0),
            egui::Align2::LEFT_TOP,
            truncate(label, max_chars),
            font.clone(),
            egui::Color32::from_rgb(35, 39, 46),
        );
    }
    painter.line_segment(
        [
            egui::pos2(body.min.x, body.min.y + 19.0),
            egui::pos2(body.max.x, body.min.y + 19.0),
        ],
        egui::Stroke::new(1.2_f32, egui::Color32::from_rgb(17, 141, 255)),
    );

    // Resolve columns and measures
    let resolved: Vec<Option<(&Table, usize)>> =
        cols.iter().map(|c| resolve_col(tables, c)).collect();
    let first_t = resolved
        .iter()
        .find_map(|x| x.map(|(t, _)| t))
        .or_else(|| {
            cols.iter().find_map(|c| {
                let m = find_measure(measures, c)?;
                tables.iter().find(|t| t.name == m.table)
            })
        });

    if let Some(first_t) = first_t {
        let rows = filtered_row_indices(first_t, tables, relationships, filters);
        let max_rows = ((body.height() - 23.0) / 18.0).floor().max(0.0) as usize;
        for (ri, &row_idx) in rows.iter().take(max_rows).enumerate() {
            let y = body.min.y + 23.0 + ri as f32 * 18.0;
            for (ci, c_name) in cols.iter().enumerate() {
                let text = if let Some(m) = find_measure(measures, c_name) {
                    let v = eval_measure_for_filters(
                        m,
                        tables,
                        measures,
                        relationships,
                        filters,
                        Some((&first_t.name, &[row_idx])),
                    )
                    .unwrap_or(0.0);
                    format_float(v)
                } else if let Some((t, col_i)) = resolved[ci] {
                    if t.name == first_t.name {
                        t.columns[col_i].values[row_idx].display()
                    } else if let Some(rel_val) =
                        lookup_related_value(first_t, row_idx, t, col_i, relationships)
                    {
                        rel_val.display()
                    } else {
                        "—".into()
                    }
                } else {
                    "—".into()
                };
                painter.text(
                    egui::pos2(body.min.x + ci as f32 * col_w + 4.0, y),
                    egui::Align2::LEFT_TOP,
                    truncate(&text, max_chars),
                    font.clone(),
                    egui::Color32::from_gray(70),
                );
            }
        }
    } else {
        painter.text(
            body.center(),
            egui::Align2::CENTER_CENTER,
            format!("Columnas: {}", cols.join(" | ")),
            font,
            egui::Color32::from_gray(120),
        );
    }
}

fn lookup_related_value<'a>(
    src_t: &'a Table,
    src_row: usize,
    dst_t: &'a Table,
    dst_col: usize,
    relationships: &[Relationship],
) -> Option<&'a Value> {
    let (src_key_name, dst_key_name) = relationships.iter().find_map(|rel| {
        if rel.from_table == src_t.name && rel.to_table == dst_t.name {
            Some((rel.from_col.as_str(), rel.to_col.as_str()))
        } else if rel.to_table == src_t.name && rel.from_table == dst_t.name {
            Some((rel.to_col.as_str(), rel.from_col.as_str()))
        } else {
            None
        }
    })?;
    let sk = src_t.column_index(src_key_name)?;
    let dk = dst_t.column_index(dst_key_name)?;
    let key = src_t.columns[sk].values[src_row].display();
    for r in 0..dst_t.row_count() {
        if dst_t.columns[dk].values[r].display() == key {
            return Some(&dst_t.columns[dst_col].values[r]);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn draw_slicer(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    filters: &mut ActiveFilters,
    accent: egui::Color32,
) {
    let Some(qref) = visual
        .bindings
        .x_axis
        .as_deref()
        .or_else(|| visual.fields.first().map(String::as_str))
    else {
        painter.text(
            body.center(),
            egui::Align2::CENTER_CENTER,
            "Asigna un campo en Eje X para filtrar",
            egui::FontId::proportional(11.0),
            egui::Color32::from_gray(130),
        );
        return;
    };

    let unique_vals: Vec<String> = if let Some((t, ci)) = resolve_col(tables, qref) {
        let mut set: Vec<String> = Vec::new();
        for v in &t.columns[ci].values {
            let s = v.display();
            if !set.contains(&s) {
                set.push(s);
                if set.len() >= 10 {
                    break;
                }
            }
        }
        set
    } else {
        vec!["2023".into(), "2024".into(), "Norte".into(), "Sur".into()]
    };

    let mut x = body.min.x + 2.0;
    let mut y = body.min.y + 4.0;
    let pill_h = 20.0;
    let font = egui::FontId::proportional((10.5 * scale).clamp(8.5, 12.0));

    for val in unique_vals {
        let pill_w = (val.chars().count() as f32 * 6.5 + 18.0).clamp(38.0, 120.0);
        if x + pill_w > body.max.x {
            x = body.min.x + 2.0;
            y += pill_h + 4.0;
        }
        if y + pill_h > body.max.y {
            break;
        }
        let p_rect = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(pill_w, pill_h));
        let active = filters
            .get(qref)
            .is_some_and(|set| set.contains(&val));

        let resp = ui.interact(
            p_rect,
            ui.id().with(("slicer", &visual.id, &val)),
            egui::Sense::click(),
        );
        if resp.clicked() {
            let entry = filters.entry(qref.to_string()).or_default();
            if !entry.remove(&val) {
                entry.insert(val.clone());
            }
        }

        let bg = if active {
            accent
        } else {
            egui::Color32::from_rgb(235, 238, 244)
        };
        let fg = if active {
            egui::Color32::WHITE
        } else {
            egui::Color32::from_rgb(45, 50, 58)
        };
        painter.rect_filled(p_rect, 4.0, bg);
        painter.text(
            p_rect.center(),
            egui::Align2::CENTER_CENTER,
            truncate(&val, 14),
            font.clone(),
            fg,
        );
        x += pill_w + 6.0;
    }
}

fn draw_map(
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &ActiveFilters,
    accent: egui::Color32,
) {
    painter.rect_filled(body, 4.0, egui::Color32::from_rgb(228, 238, 248));
    let data = compute_series(visual, tables, measures, relationships, filters).unwrap_or_else(|| {
        vec![
            ("Norte".into(), 65.0),
            ("Centro".into(), 90.0),
            ("Sur".into(), 45.0),
            ("Este".into(), 72.0),
        ]
    });
    let max_v = data.iter().map(|(_, v)| *v).fold(1.0_f64, f64::max).max(1.0);
    for (i, (lbl, val)) in data.iter().take(8).enumerate() {
        let fx = 0.18 + ((i * 37) % 65) as f32 / 100.0;
        let fy = 0.22 + ((i * 53) % 55) as f32 / 100.0;
        let center = egui::pos2(
            body.min.x + body.width() * fx,
            body.min.y + body.height() * fy,
        );
        let r = (8.0 + ((val / max_v) as f32) * 18.0) * scale.clamp(0.7, 1.2);
        painter.circle_filled(
            center,
            r,
            egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 150),
        );
        painter.circle_stroke(center, r, egui::Stroke::new(1.5_f32, accent));
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            truncate(lbl, 10),
            egui::FontId::proportional((9.5 * scale).clamp(8.0, 11.5)),
            egui::Color32::from_rgb(25, 30, 40),
        );
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}
