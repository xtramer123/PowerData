//! Renders Power BI visual containers on the Report Canvas, using real data
//! from `loaded_tables` when bound (including cross-filtering from slicers),
//! or clean previews for `.pbix` metadata-only reports.

use crate::data::dax::{eval_dax, parse_dax, DaxContext, Measure};
use crate::data::table::{Relationship, Table};
use crate::data::value::Value;
use crate::pbix::{AggFunc, VisualContainer};
use eframe::egui;
use std::cmp::Ordering;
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
    VisualCatalogItem { vtype: "clusteredColumnChart", short_label: "Columnas", full_name: "Gráfico de columnas agrupadas" },
    VisualCatalogItem { vtype: "stackedColumnChart", short_label: "Col. apiladas", full_name: "Gráfico de columnas apiladas" },
    VisualCatalogItem { vtype: "hundredPercentStackedColumnChart", short_label: "Col. 100%", full_name: "Columnas 100% apiladas" },
    VisualCatalogItem { vtype: "barChart", short_label: "Barras", full_name: "Gráfico de barras" },
    VisualCatalogItem { vtype: "stackedBarChart", short_label: "Barras apil.", full_name: "Gráfico de barras apiladas" },
    VisualCatalogItem { vtype: "lineChart", short_label: "Líneas", full_name: "Gráfico de líneas" },
    VisualCatalogItem { vtype: "areaChart", short_label: "Área", full_name: "Gráfico de áreas" },
    VisualCatalogItem { vtype: "lineClusteredColumnComboChart", short_label: "Combinado", full_name: "Columnas agrupadas y líneas" },
    VisualCatalogItem { vtype: "pieChart", short_label: "Circular", full_name: "Gráfico circular" },
    VisualCatalogItem { vtype: "donutChart", short_label: "Anillos", full_name: "Gráfico de anillos" },
    VisualCatalogItem { vtype: "funnel", short_label: "Embudo", full_name: "Gráfico de embudo" },
    VisualCatalogItem { vtype: "treemap", short_label: "Rectángulos", full_name: "Gráfico de rectángulos (Treemap)" },
    VisualCatalogItem { vtype: "waterfallChart", short_label: "Cascada", full_name: "Gráfico de cascada" },
    VisualCatalogItem { vtype: "scatterChart", short_label: "Dispersión", full_name: "Gráfico de dispersión" },
    VisualCatalogItem { vtype: "gauge", short_label: "Medidor", full_name: "Medidor (Gauge)" },
    VisualCatalogItem { vtype: "kpi", short_label: "KPI", full_name: "Indicador KPI" },
    VisualCatalogItem { vtype: "card", short_label: "Tarjeta", full_name: "Tarjeta KPI" },
    VisualCatalogItem { vtype: "multiRowCard", short_label: "Multi-tarjeta", full_name: "Tarjeta de varias filas" },
    VisualCatalogItem { vtype: "tableEx", short_label: "Tabla", full_name: "Tabla" },
    VisualCatalogItem { vtype: "matrix", short_label: "Matriz", full_name: "Matriz (Tabla dinámica)" },
    VisualCatalogItem { vtype: "slicer", short_label: "Segmentación", full_name: "Segmentación de datos" },
    VisualCatalogItem { vtype: "filledMap", short_label: "Mapa", full_name: "Mapa coroplético / burbujas" },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualNumberFormat {
    pub decimals: u8,
    pub show_all: bool,
}

impl VisualNumberFormat {
    pub const DEFAULT: Self = Self {
        decimals: 2,
        show_all: false,
    };
}

thread_local! {
    static ACTIVE_NUM_FMT: std::cell::Cell<VisualNumberFormat> =
        const { std::cell::Cell::new(VisualNumberFormat::DEFAULT) };
}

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
    num_fmt: VisualNumberFormat,
) {
    let prev_fmt = ACTIVE_NUM_FMT.with(|c| c.replace(num_fmt));
    struct RestoreNumFmt(VisualNumberFormat);
    impl Drop for RestoreNumFmt {
        fn drop(&mut self) {
            ACTIVE_NUM_FMT.with(|c| c.set(self.0));
        }
    }
    let _restore_fmt = RestoreNumFmt(prev_fmt);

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
        "kpi" => draw_kpi(painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent),
        "multiRowCard" => draw_multi_card(painter, body, visual, scale, loaded_tables, relationships, filters, accent),
        "clusteredColumnChart" | "columnChart" => {
            draw_column_chart(ui, painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent);
        }
        "stackedColumnChart" => {
            draw_stacked_column_chart(ui, painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent, false);
        }
        "hundredPercentStackedColumnChart" => {
            draw_stacked_column_chart(ui, painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent, true);
        }
        "barChart" | "clusteredBarChart" => {
            draw_bar_chart(ui, painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent);
        }
        "stackedBarChart" => {
            draw_stacked_bar_chart(ui, painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent);
        }
        "lineChart" | "areaChart" => {
            let filled = visual.visual_type == "areaChart";
            draw_line_chart(painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent, filled);
        }
        "lineClusteredColumnComboChart" => {
            draw_combo_chart(ui, painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent);
        }
        "pieChart" | "donutChart" => {
            let donut = visual.visual_type == "donutChart";
            draw_pie_chart(painter, body, visual, scale, loaded_tables, measures, relationships, filters, donut);
        }
        "funnel" => draw_funnel(ui, painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent),
        "treemap" => draw_treemap(ui, painter, body, visual, scale, loaded_tables, measures, relationships, filters),
        "waterfallChart" => draw_waterfall(ui, painter, body, visual, scale, loaded_tables, measures, relationships, filters, accent),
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
    filtered_row_indices_with_override(table, all_tables, relationships, filters, None)
}

fn propagate_table_filters<'a>(
    all_tables: &'a [Table],
    relationships: &[Relationship],
    filters: &ActiveFilters,
    override_table_rows: Option<(&str, &[usize])>,
) -> HashMap<&'a str, Vec<usize>> {
    let mut map: HashMap<&'a str, Vec<usize>> = all_tables
        .iter()
        .map(|t| (t.name.as_str(), direct_filtered_rows(t, filters)))
        .collect();
    if let Some((ot, orows)) = override_table_rows {
        if let Some(target) = all_tables.iter().find(|t| t.name == ot) {
            map.insert(target.name.as_str(), orows.to_vec());
        }
    }

    if relationships.is_empty()
        || (override_table_rows.is_none() && filters.values().all(|s| s.is_empty()))
    {
        return map;
    }

    // Propagate filters across relationships (bidirectional fixpoint)
    for _ in 0..all_tables.len().max(1) {
        let mut changed = false;
        for rel in relationships {
            if rel.from_table == rel.to_table {
                continue;
            }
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

    map
}

fn filtered_row_indices_with_override(
    table: &Table,
    all_tables: &[Table],
    relationships: &[Relationship],
    filters: &ActiveFilters,
    override_table_rows: Option<(&str, &[usize])>,
) -> Vec<usize> {
    propagate_table_filters(all_tables, relationships, filters, override_table_rows)
        .remove(table.name.as_str())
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
    let propagated = propagate_table_filters(tables, relationships, filters, override_table_rows);
    let borrowed: Vec<(&str, Vec<usize>)> = tables
        .iter()
        .map(|t| {
            let rows = propagated
                .get(t.name.as_str())
                .cloned()
                .unwrap_or_else(|| (0..t.row_count()).collect());
            (t.name.as_str(), rows)
        })
        .collect();
    let ctx = DaxContext {
        tables,
        measures,
        relationships,
        row_ctx: None,
        row_filters: &borrowed,
        vars: &[],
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
    compute_series_for_y(visual, 0, tables, measures, relationships, filters)
}

fn compute_series_for_y(
    visual: &VisualContainer,
    y_idx: usize,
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

    let y_binding = visual.bindings.y_axis.get(y_idx);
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

    if let Some((yr, func)) = y_binding {
        if let Some((yt, yi)) = resolve_col(tables, yr) {
            if yt.name != t.name {
                // Cross-table plain-column aggregation via relationships
                let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
                for r in rows {
                    let key = t.columns[x_idx].values[r].display();
                    groups.entry(key).or_default().push(r);
                }
                let mut out: Vec<(String, f64)> = groups
                    .into_iter()
                    .map(|(k, r_idx)| {
                        let linked = filtered_row_indices_with_override(
                            yt,
                            tables,
                            relationships,
                            filters,
                            Some((&t.name, &r_idx)),
                        );
                        let vals: Vec<&Value> =
                            linked.iter().map(|&lr| &yt.columns[yi].values[lr]).collect();
                        (k, aggregate_values(&vals, *func))
                    })
                    .collect();
                out.truncate(12);
                return Some(out);
            }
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

/// Computes `(legend_keys, Vec<(x_category, values_per_legend_key)>)` when `visual.bindings.legend` is set.
#[allow(clippy::type_complexity)]
fn compute_legend_series(
    visual: &VisualContainer,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &ActiveFilters,
) -> Option<(Vec<String>, Vec<(String, Vec<f64>)>)> {
    let leg_ref = visual.bindings.legend.as_deref()?;
    let x_ref = visual
        .bindings
        .x_axis
        .as_deref()
        .or_else(|| visual.bindings.rows.first().map(String::as_str))?;
    let (t, x_idx) = resolve_col(tables, x_ref)?;
    let (lt, leg_idx) = resolve_col(tables, leg_ref)?;
    let rows = filtered_row_indices(t, tables, relationships, filters);

    let y_binding = visual.bindings.y_axis.first();
    let measure = y_binding.and_then(|(yr, _)| find_measure(measures, yr));
    let y_info = y_binding.and_then(|(yr, func)| {
        resolve_col(tables, yr).map(|(yt, yi)| (yt, yi, *func))
    });

    let mut legend_keys: Vec<String> = Vec::new();
    let mut grid: BTreeMap<String, HashMap<String, Vec<usize>>> = BTreeMap::new();

    for r in rows {
        let x_key = t.columns[x_idx].values[r].display();
        let l_key = if lt.name == t.name {
            lt.columns[leg_idx].values[r].display()
        } else {
            lookup_related_value(t, r, lt, leg_idx, relationships)
                .map(Value::display)
                .unwrap_or_else(|| "—".into())
        };
        if !legend_keys.contains(&l_key) && legend_keys.len() < 6 {
            legend_keys.push(l_key.clone());
        }
        if legend_keys.contains(&l_key) {
            grid.entry(x_key)
                .or_default()
                .entry(l_key)
                .or_default()
                .push(r);
        }
    }

    if legend_keys.is_empty() {
        return None;
    }

    let mut series: Vec<(String, Vec<f64>)> = Vec::new();
    for (x_key, by_leg) in grid.into_iter().take(12) {
        let mut vals = Vec::with_capacity(legend_keys.len());
        for lk in &legend_keys {
            let v = if let Some(r_idx) = by_leg.get(lk) {
                if let Some(m) = measure {
                    eval_measure_for_filters(
                        m,
                        tables,
                        measures,
                        relationships,
                        filters,
                        Some((&t.name, r_idx)),
                    )
                    .unwrap_or(0.0)
                } else if let Some((yt, yi, func)) = y_info {
                    if yt.name == t.name {
                        let cell_vals: Vec<&Value> =
                            r_idx.iter().map(|&r| &yt.columns[yi].values[r]).collect();
                        aggregate_values(&cell_vals, func)
                    } else {
                        let linked = filtered_row_indices_with_override(
                            yt,
                            tables,
                            relationships,
                            filters,
                            Some((&t.name, r_idx)),
                        );
                        let cell_vals: Vec<&Value> =
                            linked.iter().map(|&lr| &yt.columns[yi].values[lr]).collect();
                        aggregate_values(&cell_vals, func)
                    }
                } else {
                    let cell_vals: Vec<&Value> =
                        r_idx.iter().map(|&r| &t.columns[x_idx].values[r]).collect();
                    aggregate_values(&cell_vals, AggFunc::Count)
                }
            } else {
                0.0
            };
            vals.push(v);
        }
        series.push((x_key, vals));
    }

    Some((legend_keys, series))
}

fn draw_legend_strip(
    painter: &egui::Painter,
    body: egui::Rect,
    legend_keys: &[String],
    scale: f32,
) -> egui::Rect {
    let strip_h = 18.0;
    let mut x = body.min.x + 2.0;
    let y = body.min.y + 4.0;
    let font = egui::FontId::proportional((9.5 * scale).clamp(8.0, 11.5));
    for (li, key) in legend_keys.iter().enumerate() {
        let col = PALETTE[li % PALETTE.len()];
        let box_rect = egui::Rect::from_min_size(egui::pos2(x, y + 1.0), egui::vec2(9.0, 9.0));
        painter.rect_filled(box_rect, 2.0, col);
        let text = truncate(key, 12);
        let approx_w = text.chars().count() as f32 * 5.8 + 18.0;
        if x + approx_w > body.max.x {
            break;
        }
        painter.text(
            egui::pos2(x + 12.0, y + 5.5),
            egui::Align2::LEFT_CENTER,
            text,
            font.clone(),
            egui::Color32::from_gray(70),
        );
        x += approx_w;
    }
    egui::Rect::from_min_max(egui::pos2(body.min.x, body.min.y + strip_h), body.max)
}

fn draw_empty_hint(painter: &egui::Painter, body: egui::Rect, scale: f32, msg: &str) {
    painter.text(
        body.center(),
        egui::Align2::CENTER_CENTER,
        msg,
        egui::FontId::proportional((11.0 * scale).clamp(9.0, 13.0)),
        egui::Color32::from_gray(135),
    );
}

fn interact_item(
    ui: &egui::Ui,
    visual: &VisualContainer,
    item_rect: egui::Rect,
    category: &str,
    tooltip_text: String,
    filters: &mut ActiveFilters,
) -> bool {
    let x_ref = visual.bindings.x_axis.as_deref();
    let is_dimmed = x_ref
        .and_then(|xr| filters.get(xr))
        .is_some_and(|set| !set.is_empty() && !set.contains(category));
    if ui.rect_contains_pointer(item_rect) {
        egui::show_tooltip_at_pointer(
            ui.ctx(),
            ui.layer_id(),
            ui.id().with(("vtip", &visual.id)),
            |ui| {
                ui.label(tooltip_text);
            },
        );
        if ui.input(|i| i.pointer.primary_clicked()) {
            if let Some(xr) = x_ref {
                let entry = filters.entry(xr.to_string()).or_default();
                if entry.contains(category) {
                    entry.remove(category);
                    if entry.is_empty() {
                        filters.remove(xr);
                    }
                } else {
                    entry.clear();
                    entry.insert(category.to_string());
                }
            }
        }
    }
    is_dimmed
}

fn maybe_dim(color: egui::Color32, dimmed: bool) -> egui::Color32 {
    if dimmed {
        egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 85)
    } else {
        color
    }
}

pub fn format_visual_num_with(f: f64, cfg: VisualNumberFormat) -> String {
    if !f.is_finite() || cfg.show_all {
        return f.to_string();
    }
    let add_commas = |int_part: &str| -> String {
        let mut rev = String::new();
        for (i, ch) in int_part.chars().rev().enumerate() {
            if i > 0 && i % 3 == 0 {
                rev.push(',');
            }
            rev.push(ch);
        }
        rev.chars().rev().collect()
    };
    let d = (cfg.decimals as usize).min(10);
    let abs = f.abs();
    if (d == 0 || (abs - abs.round()).abs() < 1e-9) && abs < 1e15 {
        let r = abs.round() as i64;
        let sign = if f < 0.0 && r != 0 { "-" } else { "" };
        return format!("{sign}{}", add_commas(&r.to_string()));
    }
    let s = format!("{abs:.d$}");
    let (int_p, dec_p) = s.split_once('.').unwrap_or((s.as_str(), ""));
    let dec_p = dec_p.trim_end_matches('0');
    let is_zero = int_p.bytes().all(|b| b == b'0') && dec_p.is_empty();
    let sign = if f < 0.0 && !is_zero { "-" } else { "" };
    let grouped = add_commas(int_p);
    if dec_p.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}.{dec_p}")
    }
}

#[allow(clippy::too_many_arguments)]
fn format_visual_num(f: f64) -> String {
    ACTIVE_NUM_FMT.with(|c| format_visual_num_with(f, c.get()))
}

fn draw_kpi(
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
    let eval_y = |idx: usize| -> Option<f64> {
        let (yr, func) = visual.bindings.y_axis.get(idx)?;
        if let Some(m) = find_measure(measures, yr) {
            return eval_measure_for_filters(m, tables, measures, relationships, filters, None);
        }
        let (t, ci) = resolve_col(tables, yr)?;
        let rows = filtered_row_indices(t, tables, relationships, filters);
        let vals: Vec<&Value> = rows.iter().map(|&r| &t.columns[ci].values[r]).collect();
        Some(aggregate_values(&vals, *func))
    };
    let Some(val) = eval_y(0) else {
        draw_empty_hint(painter, body, scale, "Asigna valor (Eje Y) y meta opcional (2o Eje Y)");
        return;
    };
    let target = eval_y(1);
    let status_col = match target {
        Some(t) if val >= t => egui::Color32::from_rgb(22, 163, 74),
        Some(_) => egui::Color32::from_rgb(220, 38, 38),
        None => accent,
    };
    let bar = egui::Rect::from_min_max(body.min, egui::pos2(body.min.x + 4.0, body.max.y));
    painter.rect_filled(bar, 2.0, status_col);
    painter.text(
        egui::pos2(body.center().x, body.center().y - 8.0 * scale),
        egui::Align2::CENTER_CENTER,
        format_visual_num(val),
        egui::FontId::proportional((26.0 * scale).clamp(14.0, 34.0)),
        status_col,
    );
    if let Some(t) = target {
        let pct = if t.abs() > f64::EPSILON {
            ((val - t) / t) * 100.0
        } else {
            0.0
        };
        let sign = if pct >= 0.0 { "+" } else { "" };
        painter.text(
            egui::pos2(body.center().x, body.center().y + 18.0 * scale),
            egui::Align2::CENTER_CENTER,
            format!("Meta: {} ({sign}{pct:.1}%)", format_visual_num(t)),
            egui::FontId::proportional((11.0 * scale).clamp(9.0, 13.0)),
            egui::Color32::from_gray(95),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_stacked_column_chart(
    ui: &egui::Ui,
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &mut ActiveFilters,
    accent: egui::Color32,
    normalized: bool,
) {
    let grouped = compute_legend_series(visual, tables, measures, relationships, filters);
    let Some((leg_keys, rows)) = grouped else {
        draw_column_chart(ui, painter, body, visual, scale, tables, measures, relationships, filters, accent);
        return;
    };
    if rows.is_empty() {
        return;
    }
    let area = draw_legend_strip(painter, body, &leg_keys, scale);
    let label_h = 18.0;
    let plot = egui::Rect::from_min_max(area.min, egui::pos2(area.max.x, (area.max.y - label_h).max(area.min.y + 16.0)));
    painter.line_segment([plot.left_bottom(), plot.right_bottom()], egui::Stroke::new(1.0_f32, egui::Color32::from_gray(190)));
    let max_total = if normalized {
        1.0
    } else {
        rows.iter()
            .map(|(_, vs)| vs.iter().filter(|&&v| v > 0.0).sum::<f64>())
            .fold(1.0_f64, f64::max)
            .max(1.0)
    };
    let slot_w = plot.width() / rows.len() as f32;
    let bar_w = (slot_w * 0.62).clamp(4.0, 56.0).min((slot_w - 2.0).max(2.0));
    let mut tip_pending = Vec::new();
    for (i, (lbl, vals)) in rows.iter().enumerate() {
        let total = vals.iter().filter(|&&v| v > 0.0).sum::<f64>().max(1e-9);
        let cx = plot.min.x + (i as f32 + 0.5) * slot_w;
        let mut y_cursor = plot.max.y;
        let avail_h = (plot.height() - 10.0).max(4.0);
        for (li, &val) in vals.iter().enumerate() {
            if val <= 0.0 {
                continue;
            }
            let frac = if normalized { val / total } else { val / max_total };
            let bh = (frac as f32 * avail_h).max(1.5);
            let rect = egui::Rect::from_min_max(
                egui::pos2(cx - bar_w * 0.5, y_cursor - bh),
                egui::pos2(cx + bar_w * 0.5, y_cursor),
            );
            let pct = val / total * 100.0;
            tip_pending.push((rect, lbl.clone(), format!("{} / {}: {} ({pct:.1}%)", lbl, leg_keys[li], format_visual_num(val)), PALETTE[li % PALETTE.len()]));
            y_cursor -= bh;
        }
        painter.text(
            egui::pos2(cx, area.max.y),
            egui::Align2::CENTER_BOTTOM,
            truncate(lbl, 9),
            egui::FontId::proportional((9.5 * scale).clamp(7.5, 11.0)),
            egui::Color32::from_gray(100),
        );
    }
    for (rect, lbl, tip, col) in tip_pending {
        let dim = interact_item(ui, visual, rect, &lbl, tip, filters);
        painter.rect_filled(rect, 1.0, maybe_dim(col, dim));
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_stacked_bar_chart(
    ui: &egui::Ui,
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &mut ActiveFilters,
    accent: egui::Color32,
) {
    let grouped = compute_legend_series(visual, tables, measures, relationships, filters);
    let Some((leg_keys, rows)) = grouped else {
        draw_bar_chart(ui, painter, body, visual, scale, tables, measures, relationships, filters, accent);
        return;
    };
    if rows.is_empty() {
        return;
    }
    let area = draw_legend_strip(painter, body, &leg_keys, scale);
    let lbl_w = (area.width() * 0.25).clamp(42.0, 96.0);
    let plot = egui::Rect::from_min_max(egui::pos2(area.min.x + lbl_w, area.min.y), area.max);
    painter.line_segment([plot.left_top(), plot.left_bottom()], egui::Stroke::new(1.0_f32, egui::Color32::from_gray(190)));
    let max_total = rows
        .iter()
        .map(|(_, vs)| vs.iter().filter(|&&v| v > 0.0).sum::<f64>())
        .fold(1.0_f64, f64::max)
        .max(1.0);
    let slot_h = plot.height() / rows.len() as f32;
    let bar_h = (slot_h * 0.65).clamp(4.0, 32.0).min((slot_h - 2.0).max(2.0));
    let avail_w = (plot.width() - 14.0).max(8.0);
    let mut items = Vec::new();
    for (i, (lbl, vals)) in rows.iter().enumerate() {
        let cy = plot.min.y + (i as f32 + 0.5) * slot_h;
        let mut x_cursor = plot.min.x;
        for (li, &val) in vals.iter().enumerate() {
            if val <= 0.0 {
                continue;
            }
            let bw = ((val / max_total) as f32 * avail_w).max(1.5);
            let rect = egui::Rect::from_min_max(
                egui::pos2(x_cursor, cy - bar_h * 0.5),
                egui::pos2(x_cursor + bw, cy + bar_h * 0.5),
            );
            items.push((rect, lbl.clone(), format!("{} / {}: {}", lbl, leg_keys[li], format_visual_num(val)), PALETTE[li % PALETTE.len()]));
            x_cursor += bw;
        }
        painter.text(
            egui::pos2(plot.min.x - 4.0, cy),
            egui::Align2::RIGHT_CENTER,
            truncate(lbl, 11),
            egui::FontId::proportional((9.5 * scale).clamp(7.5, 11.0)),
            egui::Color32::from_gray(90),
        );
    }
    for (rect, lbl, tip, col) in items {
        let dim = interact_item(ui, visual, rect, &lbl, tip, filters);
        painter.rect_filled(rect, 1.0, maybe_dim(col, dim));
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_combo_chart(
    ui: &egui::Ui,
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &mut ActiveFilters,
    accent: egui::Color32,
) {
    draw_column_chart(ui, painter, body, visual, scale, tables, measures, relationships, filters, accent);
    let Some(line_data) = compute_series_for_y(visual, 1, tables, measures, relationships, filters) else {
        return;
    };
    if line_data.len() < 2 {
        return;
    }
    let label_h = 18.0;
    let plot = egui::Rect::from_min_max(body.min, egui::pos2(body.max.x, (body.max.y - label_h).max(body.min.y + 16.0)));
    let max_v = line_data.iter().map(|(_, v)| *v).fold(1.0_f64, f64::max).max(1.0);
    let slot_w = plot.width() / line_data.len() as f32;
    let line_col = egui::Color32::from_rgb(230, 108, 55);
    let pts: Vec<egui::Pos2> = line_data
        .iter()
        .enumerate()
        .map(|(i, (_, v))| {
            let x = plot.min.x + (i as f32 + 0.5) * slot_w;
            let y = plot.max.y - ((*v / max_v) as f32) * (plot.height() - 14.0).max(4.0);
            egui::pos2(x, y)
        })
        .collect();
    for w in pts.windows(2) {
        painter.line_segment([w[0], w[1]], egui::Stroke::new(2.2_f32, line_col));
    }
    for p in pts {
        painter.circle_filled(p, 3.5, line_col);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_funnel(
    ui: &egui::Ui,
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &mut ActiveFilters,
    accent: egui::Color32,
) {
    let Some(mut data) = compute_series(visual, tables, measures, relationships, filters) else {
        draw_empty_hint(painter, body, scale, "Asigna Eje X y Eje Y para el embudo");
        return;
    };
    if data.is_empty() {
        return;
    }
    data.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
    let max_v = data[0].1.max(1e-9);
    let slot_h = body.height() / data.len() as f32;
    let bar_h = (slot_h * 0.72).clamp(6.0, 38.0);
    let avail_w = (body.width() - 90.0).max(20.0);
    let cx = body.center().x;
    for (i, (lbl, val)) in data.iter().enumerate() {
        let cy = body.min.y + (i as f32 + 0.5) * slot_h;
        let pct = (*val / max_v * 100.0).clamp(0.0, 100.0);
        let bw = ((*val / max_v) as f32 * avail_w).max(8.0);
        let rect = egui::Rect::from_min_max(
            egui::pos2(cx - bw * 0.5, cy - bar_h * 0.5),
            egui::pos2(cx + bw * 0.5, cy + bar_h * 0.5),
        );
        let dim = interact_item(
            ui,
            visual,
            rect,
            lbl,
            format!("{lbl}: {} ({pct:.1}%)", format_visual_num(*val)),
            filters,
        );
        let col = if i == 0 { accent } else { PALETTE[i % PALETTE.len()] };
        painter.rect_filled(rect, 3.0, maybe_dim(col, dim));
        painter.text(
            egui::pos2(cx, cy),
            egui::Align2::CENTER_CENTER,
            format!("{} ({pct:.0}%)", truncate(lbl, 12)),
            egui::FontId::proportional((9.5 * scale).clamp(8.0, 11.5)),
            egui::Color32::WHITE,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_treemap(
    ui: &egui::Ui,
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &mut ActiveFilters,
) {
    let Some(mut data) = compute_series(visual, tables, measures, relationships, filters) else {
        draw_empty_hint(painter, body, scale, "Asigna Eje X y Eje Y para rectángulos");
        return;
    };
    data.retain(|(_, v)| *v > 0.0);
    if data.is_empty() {
        return;
    }
    data.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
    let mut rects = Vec::new();
    layout_treemap(body, &data, 0, &mut rects);
    let total: f64 = data.iter().map(|(_, v)| *v).sum::<f64>().max(1e-9);
    for (rect, lbl, val, idx) in rects {
        let pct = val / total * 100.0;
        let dim = interact_item(
            ui,
            visual,
            rect,
            &lbl,
            format!("{lbl}: {} ({pct:.1}%)", format_visual_num(val)),
            filters,
        );
        let fill = maybe_dim(PALETTE[idx % PALETTE.len()], dim);
        painter.rect_filled(rect.shrink(1.0), 2.0, fill);
        if rect.width() > 42.0 && rect.height() > 22.0 {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("{}\n{}", truncate(&lbl, 12), format_visual_num(val)),
                egui::FontId::proportional((9.5 * scale).clamp(8.0, 11.5)),
                egui::Color32::WHITE,
            );
        }
    }
}

fn layout_treemap(
    area: egui::Rect,
    items: &[(String, f64)],
    base_idx: usize,
    out: &mut Vec<(egui::Rect, String, f64, usize)>,
) {
    if items.is_empty() || area.width() <= 2.0 || area.height() <= 2.0 {
        return;
    }
    if items.len() == 1 {
        out.push((area, items[0].0.clone(), items[0].1, base_idx));
        return;
    }
    let total: f64 = items.iter().map(|(_, v)| *v).sum::<f64>().max(1e-9);
    let mut acc = 0.0;
    let mut split = 1;
    for (i, (_, v)) in items.iter().enumerate() {
        acc += *v;
        if acc >= total * 0.5 || i + 2 >= items.len() {
            split = (i + 1).min(items.len() - 1);
            break;
        }
    }
    let frac = (items[..split].iter().map(|(_, v)| *v).sum::<f64>() / total) as f32;
    let (a, b) = if area.width() >= area.height() {
        let mid_x = area.min.x + area.width() * frac;
        (
            egui::Rect::from_min_max(area.min, egui::pos2(mid_x, area.max.y)),
            egui::Rect::from_min_max(egui::pos2(mid_x, area.min.y), area.max),
        )
    } else {
        let mid_y = area.min.y + area.height() * frac;
        (
            egui::Rect::from_min_max(area.min, egui::pos2(area.max.x, mid_y)),
            egui::Rect::from_min_max(egui::pos2(area.min.x, mid_y), area.max),
        )
    };
    layout_treemap(a, &items[..split], base_idx, out);
    layout_treemap(b, &items[split..], base_idx + split, out);
}

#[allow(clippy::too_many_arguments)]
fn draw_waterfall(
    ui: &egui::Ui,
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &mut ActiveFilters,
    accent: egui::Color32,
) {
    let Some(data) = compute_series(visual, tables, measures, relationships, filters) else {
        draw_empty_hint(painter, body, scale, "Asigna Eje X y Eje Y para cascada");
        return;
    };
    if data.is_empty() {
        return;
    }
    let mut running = 0.0f64;
    let mut min_y = 0.0f64;
    let mut max_y = 0.0f64;
    let mut spans = Vec::with_capacity(data.len());
    for (lbl, delta) in &data {
        let next = running + *delta;
        min_y = min_y.min(running).min(next);
        max_y = max_y.max(running).max(next);
        spans.push((lbl.clone(), running, next, *delta));
        running = next;
    }
    let range = (max_y - min_y).max(1.0);
    let label_h = 18.0;
    let plot = egui::Rect::from_min_max(body.min, egui::pos2(body.max.x, (body.max.y - label_h).max(body.min.y + 16.0)));
    let map_y = |v: f64| plot.max.y - (((v - min_y) / range) as f32) * (plot.height() - 14.0).max(4.0);
    let n_bars = spans.len() + 1;
    let slot_w = plot.width() / n_bars as f32;
    let bar_w = (slot_w * 0.62).clamp(4.0, 48.0);
    for (i, (lbl, y0, y1, delta)) in spans.iter().enumerate() {
        let cx = plot.min.x + (i as f32 + 0.5) * slot_w;
        let top = map_y(y0.max(*y1));
        let bot = map_y(y0.min(*y1)).max(top + 2.0);
        let rect = egui::Rect::from_min_max(egui::pos2(cx - bar_w * 0.5, top), egui::pos2(cx + bar_w * 0.5, bot));
        let col = if *delta >= 0.0 {
            egui::Color32::from_rgb(22, 163, 74)
        } else {
            egui::Color32::from_rgb(220, 38, 38)
        };
        let dim = interact_item(ui, visual, rect, lbl, format!("{lbl}: {}", format_visual_num(*delta)), filters);
        painter.rect_filled(rect, 1.5, maybe_dim(col, dim));
        painter.text(
            egui::pos2(cx, body.max.y),
            egui::Align2::CENTER_BOTTOM,
            truncate(lbl, 7),
            egui::FontId::proportional((9.0 * scale).clamp(7.5, 10.5)),
            egui::Color32::from_gray(100),
        );
    }
    let tx = plot.min.x + (spans.len() as f32 + 0.5) * slot_w;
    let top = map_y(running.max(0.0));
    let bot = map_y(running.min(0.0)).max(top + 2.0);
    let t_rect = egui::Rect::from_min_max(egui::pos2(tx - bar_w * 0.5, top), egui::pos2(tx + bar_w * 0.5, bot));
    painter.rect_filled(t_rect, 1.5, accent);
    painter.text(
        egui::pos2(tx, body.max.y),
        egui::Align2::CENTER_BOTTOM,
        "Total",
        egui::FontId::proportional((9.0 * scale).clamp(7.5, 10.5)),
        egui::Color32::from_gray(70),
    );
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
            (format_visual_num(res), format!("[M] {}", m.name))
        } else if let Some((t, ci)) = resolve_col(tables, y_ref) {
            let rows = filtered_row_indices(t, tables, relationships, filters);
            let vals: Vec<&Value> = rows.iter().map(|&r| &t.columns[ci].values[r]).collect();
            let res = aggregate_values(&vals, *func);
            (format_visual_num(res), format!("{} ({})", func.label(), y_ref))
        } else {
            ("—".into(), y_ref.clone())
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
                    (y_ref.clone(), format_visual_num(aggregate_values(&vals, *func)))
                } else {
                    (y_ref.clone(), "—".into())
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

#[allow(clippy::too_many_arguments)]
fn draw_column_chart(
    ui: &egui::Ui,
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &mut ActiveFilters,
    accent: egui::Color32,
) {
    if let Some((leg_keys, grouped)) = compute_legend_series(visual, tables, measures, relationships, filters) {
        if grouped.is_empty() {
            return;
        }
        let area = draw_legend_strip(painter, body, &leg_keys, scale);
        let label_h = 18.0;
        let plot = egui::Rect::from_min_max(area.min, egui::pos2(area.max.x, (area.max.y - label_h).max(area.min.y + 16.0)));
        painter.line_segment([plot.left_bottom(), plot.right_bottom()], egui::Stroke::new(1.0_f32, egui::Color32::from_gray(190)));
        let max_v = grouped
            .iter()
            .flat_map(|(_, vs)| vs.iter().copied())
            .fold(1.0_f64, f64::max)
            .max(1.0);
        let slot_w = plot.width() / grouped.len() as f32;
        let n_leg = leg_keys.len().max(1) as f32;
        let sub_w = ((slot_w * 0.78) / n_leg).clamp(3.0, 28.0);
        let mut items = Vec::new();
        for (i, (lbl, vals)) in grouped.iter().enumerate() {
            let group_w = sub_w * n_leg;
            let start_x = plot.min.x + (i as f32 + 0.5) * slot_w - group_w * 0.5;
            for (li, &val) in vals.iter().enumerate() {
                let bh = if val > 0.0 {
                    (((val / max_v) as f32) * (plot.height() - 14.0).max(4.0)).max(2.0)
                } else {
                    0.0
                };
                let x0 = start_x + li as f32 * sub_w;
                let b_rect = egui::Rect::from_min_max(
                    egui::pos2(x0, plot.max.y - bh),
                    egui::pos2((x0 + sub_w - 1.0).max(x0 + 2.0), plot.max.y),
                );
                items.push((b_rect, lbl.clone(), format!("{} / {}: {}", lbl, leg_keys[li], format_visual_num(val)), PALETTE[li % PALETTE.len()]));
            }
            let cx = plot.min.x + (i as f32 + 0.5) * slot_w;
            painter.text(
                egui::pos2(cx, area.max.y),
                egui::Align2::CENTER_BOTTOM,
                truncate(lbl, 9),
                egui::FontId::proportional((9.5 * scale).clamp(7.5, 11.0)),
                egui::Color32::from_gray(100),
            );
        }
        for (rect, lbl, tip, col) in items {
            let dim = interact_item(ui, visual, rect, &lbl, tip, filters);
            painter.rect_filled(rect, 2.0, maybe_dim(col, dim));
        }
        return;
    }

    let Some(data) = compute_series(visual, tables, measures, relationships, filters) else {
        draw_empty_hint(painter, body, scale, "Asigna Eje X y Eje Y para graficar");
        return;
    };
    if data.is_empty() {
        return;
    }
    let label_h = 18.0;
    let plot = egui::Rect::from_min_max(body.min, egui::pos2(body.max.x, (body.max.y - label_h).max(body.min.y + 16.0)));
    painter.line_segment([plot.left_bottom(), plot.right_bottom()], egui::Stroke::new(1.0_f32, egui::Color32::from_gray(190)));
    let max_v = data.iter().map(|(_, v)| *v).fold(1.0_f64, f64::max).max(1.0);
    let slot_w = plot.width() / data.len() as f32;
    let bar_w = (slot_w * 0.62).clamp(3.0, 56.0).min((slot_w - 2.0).max(2.0));

    for (i, (lbl, val)) in data.iter().enumerate() {
        let cx = plot.min.x + (i as f32 + 0.5) * slot_w;
        let bh = if *val > 0.0 {
            (((val / max_v) as f32) * (plot.height() - 14.0).max(4.0)).max(2.0)
        } else {
            0.0
        };
        let b_rect = egui::Rect::from_min_max(
            egui::pos2(cx - bar_w * 0.5, plot.max.y - bh),
            egui::pos2(cx + bar_w * 0.5, plot.max.y),
        );
        let dim = interact_item(ui, visual, b_rect, lbl, format!("{lbl}: {}", format_visual_num(*val)), filters);
        painter.rect_filled(b_rect, 2.0, maybe_dim(accent, dim));

        if visual.format.show_labels {
            painter.text(
                egui::pos2(cx, b_rect.min.y - 2.0),
                egui::Align2::CENTER_BOTTOM,
                format_visual_num(*val),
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

#[allow(clippy::too_many_arguments)]
fn draw_bar_chart(
    ui: &egui::Ui,
    painter: &egui::Painter,
    body: egui::Rect,
    visual: &VisualContainer,
    scale: f32,
    tables: &[Table],
    measures: &[Measure],
    relationships: &[Relationship],
    filters: &mut ActiveFilters,
    accent: egui::Color32,
) {
    if let Some((leg_keys, grouped)) = compute_legend_series(visual, tables, measures, relationships, filters) {
        if grouped.is_empty() {
            return;
        }
        let area = draw_legend_strip(painter, body, &leg_keys, scale);
        let lbl_w = (area.width() * 0.25).clamp(42.0, 96.0);
        let plot = egui::Rect::from_min_max(egui::pos2(area.min.x + lbl_w, area.min.y), area.max);
        painter.line_segment([plot.left_top(), plot.left_bottom()], egui::Stroke::new(1.0_f32, egui::Color32::from_gray(190)));
        let max_v = grouped
            .iter()
            .flat_map(|(_, vs)| vs.iter().copied())
            .fold(1.0_f64, f64::max)
            .max(1.0);
        let slot_h = plot.height() / grouped.len() as f32;
        let n_leg = leg_keys.len().max(1) as f32;
        let sub_h = ((slot_h * 0.78) / n_leg).clamp(2.5, 22.0);
        let bar_area_w = (plot.width() - 42.0).max(8.0);
        let mut items = Vec::new();
        for (i, (lbl, vals)) in grouped.iter().enumerate() {
            let group_h = sub_h * n_leg;
            let start_y = plot.min.y + (i as f32 + 0.5) * slot_h - group_h * 0.5;
            for (li, &val) in vals.iter().enumerate() {
                let bw = if val > 0.0 {
                    (((val / max_v) as f32) * bar_area_w).max(2.0)
                } else {
                    0.0
                };
                let y0 = start_y + li as f32 * sub_h;
                let b_rect = egui::Rect::from_min_max(
                    egui::pos2(plot.min.x, y0),
                    egui::pos2(plot.min.x + bw, (y0 + sub_h - 1.0).max(y0 + 2.0)),
                );
                items.push((b_rect, lbl.clone(), format!("{} / {}: {}", lbl, leg_keys[li], format_visual_num(val)), PALETTE[li % PALETTE.len()]));
            }
            let cy = plot.min.y + (i as f32 + 0.5) * slot_h;
            painter.text(
                egui::pos2(plot.min.x - 4.0, cy),
                egui::Align2::RIGHT_CENTER,
                truncate(lbl, 11),
                egui::FontId::proportional((9.5 * scale).clamp(7.5, 11.0)),
                egui::Color32::from_gray(90),
            );
        }
        for (rect, lbl, tip, col) in items {
            let dim = interact_item(ui, visual, rect, &lbl, tip, filters);
            painter.rect_filled(rect, 2.0, maybe_dim(col, dim));
        }
        return;
    }

    let Some(data) = compute_series(visual, tables, measures, relationships, filters) else {
        draw_empty_hint(painter, body, scale, "Asigna Eje X y Eje Y para graficar");
        return;
    };
    if data.is_empty() {
        return;
    }
    let lbl_w = (body.width() * 0.25).clamp(42.0, 96.0);
    let plot = egui::Rect::from_min_max(egui::pos2(body.min.x + lbl_w, body.min.y), body.max);
    painter.line_segment([plot.left_top(), plot.left_bottom()], egui::Stroke::new(1.0_f32, egui::Color32::from_gray(190)));
    let max_v = data.iter().map(|(_, v)| *v).fold(1.0_f64, f64::max).max(1.0);
    let slot_h = plot.height() / data.len() as f32;
    let bar_h = (slot_h * 0.65).clamp(3.0, 32.0).min((slot_h - 2.0).max(2.0));
    let bar_area_w = (plot.width() - 44.0).max(8.0);

    for (i, (lbl, val)) in data.iter().enumerate() {
        let cy = plot.min.y + (i as f32 + 0.5) * slot_h;
        let bw = if *val > 0.0 {
            (((val / max_v) as f32) * bar_area_w).max(2.0)
        } else {
            0.0
        };
        let b_rect = egui::Rect::from_min_max(
            egui::pos2(plot.min.x, cy - bar_h * 0.5),
            egui::pos2(plot.min.x + bw, cy + bar_h * 0.5),
        );
        let dim = interact_item(ui, visual, b_rect, lbl, format!("{lbl}: {}", format_visual_num(*val)), filters);
        painter.rect_filled(b_rect, 2.0, maybe_dim(accent, dim));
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
                format_visual_num(*val),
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
    let Some(data) = compute_series(visual, tables, measures, relationships, filters) else {
        draw_empty_hint(painter, body, scale, "Asigna Eje X y Eje Y para graficar");
        return;
    };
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
    let Some(data) = compute_series(visual, tables, measures, relationships, filters) else {
        draw_empty_hint(painter, body, scale, "Asigna Eje X y Eje Y para graficar");
        return;
    };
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
    let Some(val) = visual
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
    else {
        draw_empty_hint(painter, body, scale, "Asigna un campo numérico en Eje Y");
        return;
    };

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
        format_visual_num(val),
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
        vec![]
    };

    if pts.is_empty() {
        draw_empty_hint(painter, body, 1.0, "Asigna columnas numéricas en Eje X y Eje Y");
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
                    format_visual_num(v)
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
        Vec::new()
    };
    if unique_vals.is_empty() {
        draw_empty_hint(painter, body, scale, "Sin valores en la columna seleccionada");
        return;
    }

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

fn project_lon_lat(rect: egui::Rect, lon: f32, lat: f32) -> egui::Pos2 {
    let nx = ((lon + 170.0) / 350.0).clamp(0.02, 0.98);
    let ny = ((76.0 - lat) / 134.0).clamp(0.03, 0.97);
    egui::pos2(rect.min.x + rect.width() * nx, rect.min.y + rect.height() * ny)
}

fn normalize_geo_name(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .replace('á', "a")
        .replace('é', "e")
        .replace('í', "i")
        .replace('ó', "o")
        .replace('ú', "u")
        .replace('ü', "u")
        .replace('ñ', "n")
}

pub fn country_lon_lat(name: &str) -> Option<(f32, f32)> {
    match normalize_geo_name(name).as_str() {
        "mexico" | "mx" => Some((-102.5, 23.6)),
        "estados unidos" | "usa" | "us" | "ee.uu." | "eeuu" | "united states" => Some((-98.5, 39.8)),
        "canada" | "ca" => Some((-106.3, 56.1)),
        "guatemala" => Some((-90.2, 15.7)),
        "costa rica" => Some((-83.7, 9.7)),
        "panama" => Some((-80.7, 8.5)),
        "cuba" => Some((-77.7, 21.5)),
        "republica dominicana" | "dominican republic" => Some((-70.1, 18.7)),
        "colombia" | "co" => Some((-74.3, 4.5)),
        "venezuela" | "ve" => Some((-66.6, 6.4)),
        "ecuador" | "ec" => Some((-78.1, -1.8)),
        "peru" | "pe" => Some((-75.0, -9.1)),
        "bolivia" | "bo" => Some((-63.5, -16.2)),
        "brasil" | "brazil" | "br" => Some((-51.9, -14.2)),
        "paraguay" | "py" => Some((-58.4, -23.4)),
        "uruguay" | "uy" => Some((-55.7, -32.5)),
        "chile" | "cl" => Some((-71.5, -35.6)),
        "argentina" | "ar" => Some((-63.6, -38.4)),
        "espana" | "spain" | "es" => Some((-3.7, 40.4)),
        "portugal" | "pt" => Some((-8.2, 39.4)),
        "francia" | "france" | "fr" => Some((2.2, 46.2)),
        "reino unido" | "uk" | "gb" | "united kingdom" | "inglaterra" => Some((-3.4, 55.3)),
        "alemania" | "germany" | "de" => Some((10.4, 51.1)),
        "italia" | "italy" | "it" => Some((12.5, 41.8)),
        "suiza" | "switzerland" | "ch" => Some((8.2, 46.8)),
        "paises bajos" | "holanda" | "netherlands" | "nl" => Some((5.2, 52.1)),
        "suecia" | "sweden" | "se" => Some((18.6, 60.1)),
        "polonia" | "poland" | "pl" => Some((19.1, 51.9)),
        "rusia" | "russia" | "ru" => Some((95.0, 61.5)),
        "turquia" | "turkey" | "tr" => Some((35.2, 38.9)),
        "marruecos" | "morocco" => Some((-7.0, 31.7)),
        "egipto" | "egypt" => Some((30.8, 26.8)),
        "nigeria" => Some((8.6, 9.0)),
        "kenia" | "kenya" => Some((37.9, -0.02)),
        "sudafrica" | "south africa" | "za" => Some((22.9, -30.5)),
        "arabia saudita" | "saudi arabia" => Some((45.0, 23.8)),
        "emiratos arabes" | "uae" => Some((53.8, 23.4)),
        "india" | "in" => Some((78.9, 20.5)),
        "china" | "cn" => Some((104.1, 35.8)),
        "japon" | "japan" | "jp" => Some((138.2, 36.2)),
        "corea del sur" | "south korea" | "kr" => Some((127.7, 35.9)),
        "indonesia" | "id" => Some((113.9, -0.7)),
        "australia" | "au" => Some((133.7, -25.2)),
        "nueva zelanda" | "new zealand" | "nz" => Some((174.8, -40.9)),
        _ => None,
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
    // Ocean background + subtle graticule
    painter.rect_filled(body, 4.0, egui::Color32::from_rgb(218, 234, 248));
    let grid_stroke = egui::Stroke::new(0.6_f32, egui::Color32::from_rgb(198, 218, 236));
    for lat in [-30.0_f32, 0.0, 30.0, 60.0] {
        let p1 = project_lon_lat(body, -170.0, lat);
        let p2 = project_lon_lat(body, 180.0, lat);
        painter.line_segment([p1, p2], grid_stroke);
    }

    // Simplified continent polygons (lon, lat)
    const CONTINENTS: &[&[(f32, f32)]] = &[
        // North & Central America
        &[(-165.0, 65.0), (-140.0, 70.0), (-95.0, 72.0), (-60.0, 52.0), (-75.0, 35.0), (-82.0, 24.0), (-95.0, 18.0), (-80.0, 8.0), (-92.0, 14.0), (-112.0, 24.0), (-124.0, 42.0), (-142.0, 60.0)],
        // South America
        &[(-78.0, 10.0), (-62.0, 10.0), (-35.0, -6.0), (-40.0, -22.0), (-55.0, -35.0), (-68.0, -54.0), (-74.0, -45.0), (-71.0, -18.0), (-81.0, -4.0)],
        // Europe
        &[(-9.0, 37.0), (-9.0, 43.0), (2.0, 51.0), (10.0, 58.0), (28.0, 70.0), (50.0, 68.0), (45.0, 45.0), (28.0, 41.0), (15.0, 38.0), (0.0, 38.0)],
        // Africa
        &[(-17.0, 15.0), (-6.0, 36.0), (12.0, 36.0), (33.0, 31.0), (50.0, 12.0), (40.0, -10.0), (32.0, -28.0), (18.0, -34.0), (12.0, -15.0), (8.0, 4.0), (-12.0, 6.0)],
        // Asia
        &[(35.0, 38.0), (50.0, 68.0), (130.0, 72.0), (170.0, 65.0), (140.0, 45.0), (122.0, 30.0), (105.0, 10.0), (80.0, 8.0), (65.0, 24.0), (55.0, 14.0), (36.0, 28.0)],
        // Australia
        &[(114.0, -22.0), (132.0, -12.0), (153.0, -26.0), (148.0, -38.0), (128.0, -32.0), (115.0, -34.0)],
    ];

    let land_fill = egui::Color32::from_rgb(236, 241, 231);
    let land_stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(176, 190, 174));
    for poly in CONTINENTS {
        let pts: Vec<egui::Pos2> = poly
            .iter()
            .map(|&(lon, lat)| project_lon_lat(body, lon, lat))
            .collect();
        painter.add(egui::Shape::convex_polygon(pts, land_fill, land_stroke));
    }

    let Some(data) = compute_series(visual, tables, measures, relationships, filters) else {
        draw_empty_hint(painter, body, scale, "Asigna una columna de países en Eje X");
        return;
    };

    let max_v = data.iter().map(|(_, v)| *v).fold(1.0_f64, f64::max).max(1.0);
    let mut fallback_idx = 0usize;
    for (lbl, val) in data.iter().take(16) {
        let center = if let Some((lon, lat)) = country_lon_lat(lbl) {
            project_lon_lat(body, lon, lat)
        } else {
            let fx = 0.14 + ((fallback_idx * 23) % 72) as f32 / 100.0;
            let fy = 0.80 - ((fallback_idx / 4) as f32 * 0.14);
            fallback_idx += 1;
            egui::pos2(
                body.min.x + body.width() * fx,
                body.min.y + body.height() * fy.clamp(0.15, 0.88),
            )
        };
        let r = (6.0 + ((val / max_v) as f32) * 14.0) * scale.clamp(0.7, 1.2);
        painter.circle_filled(
            center,
            r,
            egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 165),
        );
        painter.circle_stroke(center, r, egui::Stroke::new(1.5_f32, accent));
        painter.text(
            center + egui::vec2(0.0, -r - 2.0),
            egui::Align2::CENTER_BOTTOM,
            format!("{} ({})", truncate(lbl, 12), format_visual_num(*val)),
            egui::FontId::proportional((9.5 * scale).clamp(8.0, 11.5)),
            egui::Color32::from_rgb(20, 28, 38),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_country_coordinates() {
        assert!(country_lon_lat("España").is_some());
        assert!(country_lon_lat("México").is_some());
        assert!(country_lon_lat("Colombia").is_some());
        assert!(country_lon_lat("Argentina").is_some());
        assert!(country_lon_lat("ProductoX").is_none());
    }

    #[test]
    fn computes_grouped_legend_series() {
        use crate::data::table::Column;
        use crate::data::value::DataType;
        let t = Table::new(
            "Ventas",
            vec![
                Column::new("Region", DataType::Text, vec![Value::text("Norte"), Value::text("Norte"), Value::text("Sur")]),
                Column::new("Cat", DataType::Text, vec![Value::text("A"), Value::text("B"), Value::text("A")]),
                Column::new("Total", DataType::Integer, vec![Value::Int(10), Value::Int(20), Value::Int(30)]),
            ],
        );
        let v = VisualContainer {
            id: "v1".into(),
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 250.0,
            visual_type: "barChart".into(),
            title: None,
            fields: vec![],
            bindings: crate::pbix::VisualBindings {
                x_axis: Some("Ventas.Region".into()),
                y_axis: vec![("Ventas.Total".into(), AggFunc::Sum)],
                legend: Some("Ventas.Cat".into()),
                ..Default::default()
            },
            format: Default::default(),
        };
        let (keys, rows) = compute_legend_series(&v, &[t], &[], &[], &HashMap::new()).unwrap();
        assert_eq!(keys, vec!["A", "B"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], ("Norte".to_string(), vec![10.0, 20.0]));
        assert_eq!(rows[1], ("Sur".to_string(), vec![30.0, 0.0]));
    }

    #[test]
    fn computes_cross_table_plain_column_series() {
        use crate::data::table::{Cardinality, Column};
        use crate::data::value::DataType;

        let categorias = Table::new(
            "Categorias",
            vec![
                Column::new("Id", DataType::Integer, vec![Value::Int(1), Value::Int(2)]),
                Column::new("Nombre", DataType::Text, vec![Value::text("Bebidas"), Value::text("Snacks")]),
            ],
        );
        let ventas = Table::new(
            "Ventas",
            vec![
                Column::new("CatId", DataType::Integer, vec![Value::Int(1), Value::Int(1), Value::Int(2)]),
                Column::new("Monto", DataType::Decimal, vec![Value::Float(40.0), Value::Float(60.0), Value::Float(25.0)]),
            ],
        );
        let rels = vec![Relationship {
            from_table: "Ventas".into(),
            from_col: "CatId".into(),
            to_table: "Categorias".into(),
            to_col: "Id".into(),
            cardinality: Cardinality::ManyToOne,
        }];
        let v = VisualContainer {
            id: "v2".into(),
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 250.0,
            visual_type: "clusteredColumnChart".into(),
            title: None,
            fields: vec![],
            bindings: crate::pbix::VisualBindings {
                x_axis: Some("Categorias.Nombre".into()),
                y_axis: vec![("Ventas.Monto".into(), AggFunc::Sum)],
                ..Default::default()
            },
            format: Default::default(),
        };
        let series = compute_series(&v, &[categorias, ventas], &[], &rels, &HashMap::new()).unwrap();
        assert_eq!(series, vec![("Bebidas".to_string(), 100.0), ("Snacks".to_string(), 25.0)]);
    }

    #[test]
    fn formats_visual_numbers_cleanly() {
        let def = VisualNumberFormat::DEFAULT;
        assert_eq!(format_visual_num_with(1262979.0395000004, def), "1,262,979.04");
        assert_eq!(format_visual_num_with(1000.0, def), "1,000");
        assert_eq!(format_visual_num_with(0.0375, def), "0.04");
        assert_eq!(format_visual_num_with(-42.5, def), "-42.5");
        assert_eq!(format_visual_num_with(-0.001, def), "0");
        assert_eq!(format_visual_num_with(0.0, def), "0");

        let zero = VisualNumberFormat { decimals: 0, show_all: false };
        assert_eq!(format_visual_num_with(1262979.0395000004, zero), "1,262,979");
        assert_eq!(format_visual_num_with(-0.4, zero), "0");

        let four = VisualNumberFormat { decimals: 4, show_all: false };
        assert_eq!(format_visual_num_with(1262979.0395000004, four), "1,262,979.0395");
        assert_eq!(format_visual_num_with(0.0375, four), "0.0375");

        let all = VisualNumberFormat { decimals: 2, show_all: true };
        assert_eq!(format_visual_num_with(1262979.0395000004, all), "1262979.0395000004");
    }

    #[test]
    fn computes_multi_hop_dax_measure_series() {
        use crate::data::table::{Cardinality, Column};
        use crate::data::value::DataType;

        let categorias = Table::new(
            "Categorías",
            vec![
                Column::new(
                    "idcategoria",
                    DataType::Integer,
                    vec![Value::Int(1), Value::Int(2), Value::Int(3)],
                ),
                Column::new(
                    "nombrecategoria",
                    DataType::Text,
                    vec![Value::text("Frutas"), Value::text("Dulces"), Value::text("Vacia")],
                ),
            ],
        );
        let productos = Table::new(
            "Productos",
            vec![
                Column::new(
                    "IdProducto",
                    DataType::Integer,
                    vec![Value::Int(10), Value::Int(20), Value::Int(30)],
                ),
                Column::new(
                    "IdCategoría",
                    DataType::Integer,
                    vec![Value::Int(1), Value::Int(1), Value::Int(2)],
                ),
            ],
        );
        let detalles = Table::new(
            "Detalles de pedidos",
            vec![
                Column::new(
                    "IdProducto",
                    DataType::Integer,
                    vec![Value::Int(10), Value::Int(20), Value::Int(30)],
                ),
                Column::new(
                    "PrecioUnidad",
                    DataType::Decimal,
                    vec![Value::Float(10.0), Value::Float(25.0), Value::Float(50.0)],
                ),
                Column::new(
                    "Cantidad",
                    DataType::Integer,
                    vec![Value::Int(2), Value::Int(4), Value::Int(1)],
                ),
                Column::new(
                    "Descuento",
                    DataType::Decimal,
                    vec![Value::Float(0.0), Value::Float(0.2), Value::Float(0.1)],
                ),
            ],
        );
        let rels = vec![
            Relationship {
                from_table: "Detalles de pedidos".into(),
                from_col: "IdProducto".into(),
                to_table: "Productos".into(),
                to_col: "IdProducto".into(),
                cardinality: Cardinality::ManyToOne,
            },
            Relationship {
                from_table: "Productos".into(),
                from_col: "IdCategoría".into(),
                to_table: "Categorías".into(),
                to_col: "idcategoria".into(),
                cardinality: Cardinality::ManyToOne,
            },
        ];
        let measures = vec![Measure {
            table: "Detalles de pedidos".into(),
            name: "Total Ventas".into(),
            expression: "SUMX('Detalles de pedidos', 'Detalles de pedidos'[PrecioUnidad] * 'Detalles de pedidos'[Cantidad] * (1 - 'Detalles de pedidos'[Descuento]))".into(),
        }];
        let v = VisualContainer {
            id: "v3".into(),
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 250.0,
            visual_type: "clusteredColumnChart".into(),
            title: None,
            fields: vec![],
            bindings: crate::pbix::VisualBindings {
                x_axis: Some("Categorías.nombrecategoria".into()),
                y_axis: vec![("Detalles de pedidos.Total Ventas".into(), AggFunc::Sum)],
                ..Default::default()
            },
            format: Default::default(),
        };
        let series = compute_series(&v, &[categorias, productos, detalles], &measures, &rels, &HashMap::new()).unwrap();
        assert_eq!(
            series,
            vec![
                ("Dulces".to_string(), 45.0),
                ("Frutas".to_string(), 100.0),
                ("Vacia".to_string(), 0.0),
            ]
        );
    }
}
