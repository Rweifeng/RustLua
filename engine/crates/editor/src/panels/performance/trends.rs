use super::*;

/// 趋势图单格高度（点）。
pub(crate) const TREND_HEIGHT: f32 = 52.0;
/// 趋势图两列之间的间距（点）。
pub(crate) const TREND_GAP: f32 = 8.0;

/// 运行时趋势：把最近 240 帧画成 2 列折线图（帧率 / 帧间隔 / CPU/GPU / draw / 顶点面数 / 内存）。
///
/// 用 `egui::Painter` 直接画折线，不引入 `egui_plot` 依赖；每格只保留最近值与
/// 最小/最大刻度，趋势细节靠折线形状表达。
pub(crate) fn draw_runtime_trends(ui: &mut egui::Ui, history: &RuntimePerfHistory) {
    if history.is_empty() {
        ui.weak("（开始播放后记录；窗口容量 240 帧）");
        return;
    }
    let mut window_frames = ui.ctx().data(|data| {
        data.get_temp::<usize>(egui::Id::new("runtime_trend_window_frames"))
            .unwrap_or(history.capacity())
    });
    window_frames = window_frames.clamp(1, history.capacity());
    ui.horizontal(|ui| {
        ui.weak(format!(
            "历史 {} / {} 帧 · 图窗 {} 帧（旧样本自动淘汰）",
            history.len(),
            history.capacity(),
            window_frames
        ));
        ui.separator();
        for (label, frames) in [("60 帧", 60), ("120 帧", 120), ("240 帧", 240)] {
            let frames = frames.min(history.capacity()).max(1);
            if ui
                .selectable_label(window_frames == frames, label)
                .clicked()
            {
                window_frames = frames;
            }
        }
    });
    ui.ctx().data_mut(|data| {
        data.insert_temp(egui::Id::new("runtime_trend_window_frames"), window_frames);
    });
    let width = ((ui.available_width() - TREND_GAP) * 0.5).max(120.0);
    let series = [
        RuntimeSeries::Fps,
        RuntimeSeries::FrameMs,
        RuntimeSeries::RenderCpuMs,
        RuntimeSeries::RenderGpuMs,
        RuntimeSeries::DrawCalls,
        RuntimeSeries::SetPassCalls,
        RuntimeSeries::Triangles,
        RuntimeSeries::Vertices,
        RuntimeSeries::MemoryMib,
    ];
    egui::Grid::new("perf_runtime_trends")
        .num_columns(2)
        .spacing([TREND_GAP, 6.0])
        .show(ui, |ui| {
            for (index, series) in series.into_iter().enumerate() {
                let mut values = history.series_slots(series);
                if values.len() > window_frames {
                    let keep_from = values.len() - window_frames;
                    values.drain(..keep_from);
                }
                if values.iter().any(Option::is_some) {
                    // E06-4：帧间隔图叠加尖峰标记（>20 ms，即跌破 60 FPS 预算）。
                    let spike_over = (series == RuntimeSeries::FrameMs).then_some(20.0);
                    draw_sparkline(
                        ui,
                        series.label(),
                        series.unit(),
                        &values,
                        series_color(series),
                        width,
                        spike_over,
                        series.target(),
                    );
                } else {
                    let (rect, _) = ui
                        .allocate_exact_size(egui::vec2(width, TREND_HEIGHT), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
                    ui.painter().text(
                        rect.left_top() + egui::vec2(4.0, 1.0),
                        egui::Align2::LEFT_TOP,
                        series.label(),
                        egui::FontId::proportional(10.0),
                        ui.visuals().weak_text_color(),
                    );
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "无可用样本",
                        egui::FontId::proportional(9.0),
                        ui.visuals().weak_text_color(),
                    );
                }
                if index % 2 == 1 {
                    ui.end_row();
                }
            }
        });
}

/// 将序列切分为连续有效样本段；缺样保留时间索引并断开连线。
pub(crate) fn sparkline_segments(values: &[Option<f32>]) -> Vec<Vec<(usize, f32)>> {
    let mut segments = Vec::new();
    let mut segment = Vec::new();
    for (index, value) in values.iter().enumerate() {
        if let Some(value) = value.filter(|value| value.is_finite()) {
            segment.push((index, value));
        } else if !segment.is_empty() {
            segments.push(std::mem::take(&mut segment));
        }
    }
    if !segment.is_empty() {
        segments.push(segment);
    }
    segments
}

/// 一格折线图：保持缺失帧的时间间距、预算参考线、尖峰标记与悬停读数。
// 八个参数都是独立的显示输入（标题/单位/数据/颜色/宽度/尖峰/参考线），各只用一次；
// 打包成结构体只会增加一个只用一处的类型，因此在此处显式豁免而不是拆参数。
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_sparkline(
    ui: &mut egui::Ui,
    label: &str,
    unit: &str,
    values: &[Option<f32>],
    color: egui::Color32,
    width: f32,
    spike_over: Option<f32>,
    target: Option<f32>,
) {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, TREND_HEIGHT), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let inner = rect.shrink2(egui::vec2(4.0, 14.0));
    let weak = ui.visuals().weak_text_color();
    painter.line_segment(
        [
            egui::pos2(inner.left(), inner.center().y),
            egui::pos2(inner.right(), inner.center().y),
        ],
        egui::Stroke::new(1.0_f32, weak.gamma_multiply(0.25)),
    );

    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    for value in values.iter().flatten().filter(|value| value.is_finite()) {
        min = min.min(*value);
        max = max.max(*value);
    }
    if let Some(target) = target.filter(|target| target.is_finite()) {
        min = min.min(target);
        max = max.max(target);
    }
    if !min.is_finite() || !max.is_finite() {
        painter.text(
            inner.center(),
            egui::Align2::CENTER_CENTER,
            "暂无可用样本",
            egui::FontId::proportional(9.0),
            weak,
        );
        return;
    }
    if (max - min).abs() <= f32::EPSILON {
        let pad = max.abs().max(1.0) * 0.05;
        min -= pad;
        max += pad;
    } else {
        let pad = (max - min) * 0.08;
        min -= pad;
        max += pad;
    }
    let span = (max - min).max(f32::EPSILON);
    let x_at = |index: usize| {
        if values.len() <= 1 {
            inner.center().x
        } else {
            inner.left() + inner.width() * index as f32 / (values.len() - 1) as f32
        }
    };
    let y_at = |value: f32| inner.bottom() - (value - min) / span * inner.height();

    if let Some(target) = target.filter(|target| target.is_finite()) {
        let y = y_at(target);
        let reference = egui::Color32::from_rgb(120, 150, 170).gamma_multiply(0.8);
        let mut x = inner.left();
        while x < inner.right() {
            let end = (x + 4.0).min(inner.right());
            painter.line_segment(
                [egui::pos2(x, y), egui::pos2(end, y)],
                egui::Stroke::new(1.0_f32, reference),
            );
            x += 7.0;
        }
        painter.text(
            egui::pos2(inner.right() - 2.0, y - 2.0),
            egui::Align2::RIGHT_BOTTOM,
            format!("目标 {}", format_value(target, unit)),
            egui::FontId::monospace(8.0),
            reference,
        );
    }

    // 每个连续数据段独立绘制。None 是真实缺样（如 GPU timestamp 不可用），不能连线伪造。
    let segments = sparkline_segments(values);
    let valid_points = segments
        .iter()
        .flat_map(|segment| segment.iter())
        .map(|(index, value)| (*index, *value, egui::pos2(x_at(*index), y_at(*value))))
        .collect::<Vec<_>>();
    for segment in segments {
        let points = segment
            .iter()
            .map(|(index, value)| egui::pos2(x_at(*index), y_at(*value)))
            .collect::<Vec<_>>();
        if points.len() >= 2 {
            painter.add(egui::Shape::line(points, egui::Stroke::new(1.4_f32, color)));
        } else if let Some(point) = points.first() {
            painter.circle_filled(*point, 2.0, color);
        }
    }

    let mut spikes = 0usize;
    if let Some(threshold) = spike_over {
        let spike_color = egui::Color32::from_rgb(240, 120, 90);
        for (index, value, _) in &valid_points {
            if *value <= threshold {
                continue;
            }
            spikes += 1;
            let x = x_at(*index);
            painter.line_segment(
                [egui::pos2(x, inner.top()), egui::pos2(x, inner.bottom())],
                egui::Stroke::new(1.0_f32, spike_color.gamma_multiply(0.6)),
            );
        }
        if spikes > 0 {
            painter.text(
                rect.left_top() + egui::vec2(4.0, 12.0),
                egui::Align2::LEFT_TOP,
                format!("尖峰 {spikes}"),
                egui::FontId::monospace(9.0),
                spike_color,
            );
        }
    }

    let current = values.iter().enumerate().rev().find_map(|(index, value)| {
        value
            .filter(|value| value.is_finite())
            .map(|value| (index, value))
    });
    painter.text(
        rect.left_top() + egui::vec2(4.0, 1.0),
        egui::Align2::LEFT_TOP,
        label,
        egui::FontId::proportional(10.0),
        weak,
    );
    painter.text(
        rect.right_top() + egui::vec2(-4.0, 1.0),
        egui::Align2::RIGHT_TOP,
        current.map_or_else(|| "暂无".to_owned(), |(_, value)| format_value(value, unit)),
        egui::FontId::monospace(10.0),
        color,
    );
    painter.text(
        rect.left_bottom() + egui::vec2(4.0, -1.0),
        egui::Align2::LEFT_BOTTOM,
        format_value(min, unit),
        egui::FontId::monospace(8.0),
        weak,
    );
    painter.text(
        rect.right_bottom() + egui::vec2(-4.0, -1.0),
        egui::Align2::RIGHT_BOTTOM,
        format_value(max, unit),
        egui::FontId::monospace(8.0),
        weak,
    );

    if response.hovered()
        && let Some(pointer) = response.hover_pos()
    {
        let relative = ((pointer.x - inner.left()) / inner.width().max(1.0)).clamp(0.0, 1.0);
        let index = (relative * values.len().saturating_sub(1) as f32).round() as usize;
        if let Some(value) = values
            .get(index)
            .copied()
            .flatten()
            .filter(|value| value.is_finite())
        {
            let sample_x = x_at(index);
            let sample_y = y_at(value);
            painter.line_segment(
                [
                    egui::pos2(sample_x, inner.top()),
                    egui::pos2(sample_x, inner.bottom()),
                ],
                egui::Stroke::new(1.0_f32, weak.gamma_multiply(0.5)),
            );
            painter.circle_filled(egui::pos2(sample_x, sample_y), 3.0, color);
            response.clone().on_hover_text(format!(
                "{} · 样本 {} / {} · {}{}{}",
                label,
                index + 1,
                values.len(),
                format_value(value, unit),
                target.map_or_else(String::new, |target| format!(
                    " · 参考线 {}",
                    format_value(target, unit)
                )),
                if spikes > 0 {
                    format!(" · 超预算尖峰 {spikes}")
                } else {
                    String::new()
                },
            ));
        } else {
            response
                .clone()
                .on_hover_text(format!("{} · 此帧无有效样本", label));
        }
    }
}

fn format_value(value: f32, unit: &str) -> String {
    if unit.is_empty() {
        format!("{value:.1}")
    } else {
        format!("{value:.1} {unit}")
    }
}

pub(crate) fn series_color(series: RuntimeSeries) -> egui::Color32 {
    match series {
        RuntimeSeries::Fps => egui::Color32::from_rgb(110, 210, 120),
        RuntimeSeries::FrameMs => egui::Color32::from_rgb(240, 180, 90),
        RuntimeSeries::RenderCpuMs => egui::Color32::from_rgb(240, 130, 90),
        RuntimeSeries::RenderGpuMs => egui::Color32::from_rgb(110, 170, 240),
        RuntimeSeries::DrawCalls => egui::Color32::from_rgb(120, 210, 220),
        RuntimeSeries::SetPassCalls => egui::Color32::from_rgb(180, 200, 110),
        RuntimeSeries::Triangles => egui::Color32::from_rgb(200, 150, 240),
        RuntimeSeries::Vertices => egui::Color32::from_rgb(160, 180, 250),
        RuntimeSeries::MemoryMib => egui::Color32::from_rgb(240, 140, 160),
    }
}
