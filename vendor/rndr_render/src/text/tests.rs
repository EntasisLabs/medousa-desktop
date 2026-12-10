use std::sync::Arc;

use rndr_core::{
    text_engine, App, Axis, Chrome, Color, Icon, Label, Layout, List, ListRows, Rect, Size,
    TextEngine, TextFace, TextSpan, TextStyle, Viewport, World, FONT_WEIGHT_REGULAR,
};
use rndr_paint::{frame, quads_snapshot, LatinFace};

use super::{ParleyText, TextEngineConfig};

fn inter(size: f32) -> TextStyle {
    TextStyle {
        family: "Inter".into(),
        size,
        weight: FONT_WEIGHT_REGULAR,
        style: rndr_core::FontStyle::Normal,
        ..TextStyle::default()
    }
}

fn bundled() -> ParleyText {
    ParleyText::bundled()
}

#[test]
fn latin_kerning_pulls_av_together() {
    let engine = bundled();
    let style = inter(16.0);
    let pair = engine.layout("AV", &style, &[], f32::INFINITY);
    let a = engine.layout("A", &style, &[], f32::INFINITY);
    let v = engine.layout("V", &style, &[], f32::INFINITY);
    assert!(pair.glyphs.len() >= 2, "glyphs {}", pair.glyphs.len());
    let apart = a.width + v.width;
    assert!(pair.width < apart - 0.2, "AV {} vs A+V {apart}", pair.width);
}

#[test]
fn arabic_runs_right_to_left() {
    let engine = bundled();
    let text = "مرحبا";
    let layout = engine.layout(text, &inter(16.0), &[], f32::INFINITY);
    assert!(layout.glyphs.len() >= 2, "glyphs {}", layout.glyphs.len());
    let first = layout.glyphs.iter().find(|glyph| glyph.start == 0).unwrap();
    let last_start = text.chars().last().unwrap().len_utf8();
    let last_at = text.len() - last_start;
    let last = layout
        .glyphs
        .iter()
        .find(|glyph| glyph.start == last_at)
        .unwrap();
    assert!(
        first.x > last.x,
        "first glyph at {} should sit right of last at {}",
        first.x,
        last.x
    );
}

#[test]
fn cjk_breaks_inside_a_narrow_measure() {
    let engine = bundled();
    let text = "漢字".repeat(12);
    let layout = engine.layout(&text, &inter(16.0), &[], 40.0);
    assert!(
        layout.lines.len() > 1,
        "lines {} width {}",
        layout.lines.len(),
        layout.width
    );
    assert!(layout.width <= 40.0 + 1.0, "width {}", layout.width);
}

#[test]
fn color_shelf_is_allocated_and_uploaded_only_when_needed() {
    let engine = bundled();
    let style = inter(16.0);
    assert!(engine.color_atlas().is_none());
    engine.layout("Plain text", &style, &[], f32::INFINITY);
    let unused = engine.take_uploads().color;
    assert_eq!((unused.width, unused.height, unused.bpp), (1, 1, 4));
    assert!(!unused.full && unused.pixels.is_empty() && unused.rects.is_empty());
    assert!(engine.color_atlas().is_none());

    engine.layout("🇺🇸", &style, &[], f32::INFINITY);
    let first = engine.take_uploads().color;
    assert!(first.full && first.rects.is_empty());
    assert_eq!((first.width, first.height), (512, 512));
    assert_eq!(first.pixels.len(), 512 * 512 * 4);
    assert!(first
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| pixel[3] != 0));
    let snapshot = engine.color_atlas().expect("color glyph shelf");
    assert_eq!(&*snapshot.rgba, &first.pixels);
    let unchanged = engine.take_uploads().color;
    assert!(!unchanged.full && unchanged.pixels.is_empty() && unchanged.rects.is_empty());
}

#[test]
fn emoji_flag_is_one_color_cluster() {
    let engine = bundled();
    let flag = "🇺🇸";
    let layout = engine.layout(flag, &inter(16.0), &[], f32::INFINITY);
    assert!(
        layout.glyphs.iter().any(|glyph| glyph.atlas == 1),
        "expected a color glyph, got {:?}",
        layout
            .glyphs
            .iter()
            .map(|glyph| (glyph.ch, glyph.atlas, glyph.start, glyph.end))
            .collect::<Vec<_>>()
    );
    let edges = &layout.lines[0].edges;
    assert_eq!(edges.first().map(|edge| edge.0), Some(0));
    assert_eq!(edges.last().map(|edge| edge.0), Some(flag.len()));
    assert_eq!(edges.len(), 2, "edges {edges:?}");
}

#[test]
fn scale_change_reshapes() {
    let engine = bundled();
    let style = inter(16.0);
    engine.layout("Hello", &style, &[], f32::INFINITY);
    let once = engine.shape_count();
    engine.layout("Hello", &style, &[], f32::INFINITY);
    assert_eq!(engine.shape_count(), once);
    engine.set_pixels_per_point(2.0);
    engine.layout("Hello", &style, &[], f32::INFINITY);
    assert!(engine.shape_count() > once);
}

#[test]
fn idle_frames_keep_packed_glyphs() {
    let engine = bundled();
    let style = inter(16.0);
    let first = engine.layout("A", &style, &[], f32::INFINITY);
    assert!(!first.glyphs.is_empty());
    let rasters = engine.raster_count();
    let evicted = engine.eviction_count();
    assert!(rasters > 0);
    for _ in 0..8 {
        engine.begin_frame();
    }
    let again = engine.layout("A", &style, &[], f32::INFINITY);
    assert_eq!(again.glyphs.len(), first.glyphs.len());
    assert_eq!(
        engine.raster_count(),
        rasters,
        "leaving the line cache re-rasterized a glyph that was still packed"
    );
    assert_eq!(engine.eviction_count(), evicted);
}

#[test]
fn unused_glyphs_are_evicted_when_the_shelf_is_full() {
    let engine = ParleyText::with_config(TextEngineConfig {
        system_fonts: false,
        atlas_size: 48,
        max_atlas: 48,
    });
    let style = inter(28.0);
    let first = engine.layout("M", &style, &[], f32::INFINITY);
    assert!(
        !first.glyphs.is_empty(),
        "M did not rasterize into a 48px atlas"
    );
    engine.begin_frame();
    engine.begin_frame();
    let before = engine.eviction_count();
    let second = engine.layout("W", &style, &[], f32::INFINITY);
    assert!(
        engine.eviction_count() > before,
        "evictions {} glyphs {:?}",
        engine.eviction_count(),
        second
            .glyphs
            .iter()
            .map(|glyph| (glyph.ch, glyph.w, glyph.h))
            .collect::<Vec<_>>()
    );
    assert!(!second.glyphs.is_empty());
}

#[test]
fn uploads_are_dirty_rects_until_the_atlas_grows() {
    let engine = bundled();
    let _ = engine.take_uploads();
    engine.layout("A", &inter(16.0), &[], f32::INFINITY);
    let dirty = engine.take_uploads();
    assert!(!dirty.coverage.full);
    assert!(!dirty.coverage.rects.is_empty());
    let again = engine.take_uploads();
    assert!(again.coverage.rects.is_empty());
    assert!(!again.coverage.full);
}

#[test]
fn scrolling_a_virtual_list_reshapes_only_new_rows() {
    let engine = Arc::new(bundled());
    let shared: Arc<dyn TextEngine> = Arc::clone(&engine) as Arc<dyn TextEngine>;
    let mut app = App::new();
    app.add_plugin(Chrome);
    app.world_mut().insert_resource(Arc::clone(&shared));
    app.world_mut().insert_resource(Viewport::new(200.0, 240.0));
    let list = app.world_mut().spawn((
        Layout {
            axis: Axis::Column,
            gap: 0.0,
            padding: 0.0,
            width: Size::Px(160.0),
            height: Size::Px(200.0),
            min_width: 0.0,
            min_height: 0.0,
        },
        Rect {
            x: 0.0,
            y: 0.0,
            w: 160.0,
            h: 200.0,
        },
        Color::rgb(0.1, 0.1, 0.12),
        List::new(1_000, 20.0),
        ListRows(fill_row),
    ));
    app.update();
    app.update();
    let warmed = shared.shape_count();
    assert!(warmed > 0, "rows were not shaped");
    app.update();
    assert_eq!(shared.shape_count(), warmed, "unchanged rows reshaped");

    app.world_mut().get_mut::<List>(list).unwrap().offset += 20.0;
    app.update();
    let scrolled = shared.shape_count();
    assert_eq!(scrolled - warmed, 1, "scroll shaped more than the new row");
    app.update();
    assert_eq!(shared.shape_count(), scrolled);
}

fn fill_row(world: &mut World, row: rndr_core::Entity, index: u32) {
    if let Some(label) = world.get_mut::<Label>(row) {
        label.text = format!("row {index}");
    }
}

#[test]
fn bundled_hello_and_resume_snapshots() {
    insta::assert_snapshot!("hello", paint_label("Hello"));
    insta::assert_snapshot!("resume", paint_label("Résumé"));
}

fn paint_label(text: &str) -> String {
    let mut app = App::new();
    let engine: Arc<dyn TextEngine> = Arc::new(bundled());
    app.world_mut().insert_resource(engine);
    app.world_mut()
        .insert_resource(TextFace(Arc::new(LatinFace)));
    app.world_mut().insert_resource(Viewport::new(220.0, 80.0));
    app.world_mut().spawn((
        Layout {
            axis: Axis::Column,
            gap: 0.0,
            padding: 0.0,
            width: Size::Px(200.0),
            height: Size::Px(48.0),
            min_width: 0.0,
            min_height: 0.0,
        },
        Color::rgb(0.12, 0.13, 0.15),
        Label::new(text),
    ));
    quads_snapshot(&frame(&mut app))
}

#[test]
fn hard_break_left_edge_stays_on_that_line() {
    let engine = bundled();
    let text = "line 5\nline 6";
    let layout = engine.layout(text, &inter(16.0), &[], 400.0);
    assert!(layout.lines.len() >= 2, "lines {}", layout.lines.len());
    for line in &layout.lines {
        if line.start == line.end {
            continue;
        }
        let y = line.y + 1.0;
        assert_eq!(
            layout.index_at(-8.0, y),
            line.start,
            "edges {:?}",
            line.edges
        );
        assert_eq!(
            layout.index_at(0.0, y),
            line.start,
            "edges {:?}",
            line.edges
        );
        let next = layout
            .lines
            .iter()
            .find(|other| other.start > line.start)
            .map(|other| other.start);
        for &(index, x) in &line.edges {
            if next == Some(index) {
                assert!(
                    x > line.width * 0.5,
                    "next line's byte {index} aliased to x={x} on {:?}",
                    line.edges
                );
            }
        }
    }
}

#[test]
fn wrapped_line_start_stays_on_that_line() {
    let engine = bundled();
    let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
    let layout = engine.layout(text, &inter(16.0), &[], 80.0);
    assert!(layout.lines.len() >= 2, "lines {}", layout.lines.len());
    let first = &layout.lines[0];
    let second = &layout.lines[1];
    assert_eq!(layout.index_at(-2.0, first.y + 1.0), first.start);
    assert_eq!(layout.index_at(0.0, first.y + 1.0), first.start);
    assert_eq!(layout.index_at(0.0, second.y + 1.0), second.start);
    let boxes = layout.selection_boxes(first.start, first.end);
    assert!(!boxes.is_empty());
    assert!(
        boxes.iter().all(|span| span.w <= first.width + 1.0),
        "selection {:?} wider than line {}",
        boxes,
        first.width
    );
}

#[test]
fn line_height_multiplier_spaces_the_lines() {
    let engine = bundled();
    let mut style = inter(36.0);
    style.line_height = Some(1.3);
    style.paragraph_spacing = 4.0;
    let layout = engine.layout("Field notes\nfrom the desk", &style, &[], f32::INFINITY);
    assert_eq!(layout.lines.len(), 2);
    let h = layout.lines[0].h;
    assert!((h - 36.0 * 1.3).abs() < 0.5, "line box {h}");
    let gap = layout.lines[1].y - layout.lines[0].y;
    assert!((gap - (36.0 * 1.3 + 4.0)).abs() < 0.5, "gap {gap}");
    let natural = engine.layout(
        "Field notes\nfrom the desk",
        &inter(36.0),
        &[],
        f32::INFINITY,
    );
    let natural_gap = natural.lines[1].y - natural.lines[0].y;
    assert!(
        (natural_gap - gap).abs() > 1.0,
        "natural {natural_gap} requested {gap}"
    );
    let small = engine.layout("A", &inter(18.0), &[], f32::INFINITY);
    let large = engine.layout("A", &inter(36.0), &[], f32::INFINITY);
    let thin = small.lines[0].underline_thickness;
    let thick = large.lines[0].underline_thickness;
    assert!(
        (thick - thin * 2.0).abs() < 0.2,
        "underline {thin} vs {thick}"
    );
    assert!(layout.lines[0].baseline > 1.0);
}

#[test]
fn bold_italic_ink_is_heavier_than_italic() {
    let engine = bundled();
    let italic = TextStyle {
        family: "Inter".into(),
        size: 32.0,
        weight: 400,
        style: rndr_core::FontStyle::Italic,
        ..TextStyle::default()
    };
    let bold_italic = TextStyle {
        weight: 700,
        ..italic.clone()
    };
    let regular = TextStyle {
        weight: 400,
        style: rndr_core::FontStyle::Normal,
        ..italic.clone()
    };
    let ink = |style: &TextStyle| {
        engine
            .layout("H", style, &[], f32::INFINITY)
            .glyphs
            .iter()
            .map(|glyph| glyph.w)
            .sum::<f32>()
    };
    let bold_w = ink(&bold_italic);
    let italic_w = ink(&italic);
    let regular_w = ink(&regular);
    assert!(
        bold_w > italic_w + 0.2,
        "bold italic {bold_w} italic {italic_w}"
    );
    assert!(
        bold_w > regular_w + 0.2,
        "bold italic {bold_w} regular {regular_w}"
    );
}

#[test]
fn a_bold_glyph_does_not_thicken_the_regular_one_after_it() {
    let ink = |engine: &ParleyText, weight: u16| {
        let style = TextStyle {
            family: "monospace".into(),
            size: 48.0,
            weight,
            ..TextStyle::default()
        };
        engine.layout("|", &style, &[], f32::INFINITY).glyphs[0].w
    };
    let regular = ink(&bundled(), FONT_WEIGHT_REGULAR);
    let engine = bundled();
    let bold = ink(&engine, 700);
    assert!(bold > regular, "bold {bold} regular {regular}");
    assert_eq!(ink(&engine, FONT_WEIGHT_REGULAR), regular);
}

#[test]
fn engine_in_the_world_is_the_one_paint_uses() {
    let mut app = App::new();
    let engine: Arc<dyn TextEngine> = Arc::new(bundled());
    app.world_mut().insert_resource(Arc::clone(&engine));
    app.update();
    let installed = text_engine(app.world());
    assert!(installed.as_any().downcast_ref::<ParleyText>().is_some());
}

fn digits_width(
    engine: &ParleyText,
    text: &str,
    style: &TextStyle,
    spans: &[rndr_core::TextSpan],
) -> f32 {
    engine.layout(text, style, spans, f32::INFINITY).width
}

#[test]
fn tabular_figures_equalize_digit_advances() {
    use rndr_core::FontFeature;
    let engine = bundled();
    let tabular = inter(16.0).feature(FontFeature::on(b"tnum"));
    let proportional = inter(16.0).feature(FontFeature::on(b"pnum"));
    let ones = digits_width(&engine, "1111", &tabular, &[]);
    let zeros = digits_width(&engine, "0000", &tabular, &[]);
    assert!(
        (ones - zeros).abs() < 0.01,
        "tnum 1111 {ones} vs 0000 {zeros}"
    );
    let ones = digits_width(&engine, "1111", &proportional, &[]);
    let zeros = digits_width(&engine, "0000", &proportional, &[]);
    assert!(ones < zeros - 1.0, "pnum 1111 {ones} vs 0000 {zeros}");
}

#[test]
fn span_features_apply_to_their_range_only() {
    use rndr_core::{FontFeature, TextSpan};
    let engine = bundled();
    let style = inter(16.0).feature(FontFeature::on(b"pnum"));
    let plain = digits_width(&engine, "1111", &style, &[]);
    let half = [TextSpan::new(0, 2, Color::rgb(1.0, 1.0, 1.0)).feature(FontFeature::on(b"tnum"))];
    let mixed = digits_width(&engine, "1111", &style, &half);
    let all = [TextSpan::new(0, 4, Color::rgb(1.0, 1.0, 1.0)).feature(FontFeature::on(b"tnum"))];
    let full = digits_width(&engine, "1111", &style, &all);
    assert!(
        plain < mixed - 0.5 && mixed < full - 0.5,
        "{plain} < {mixed} < {full}"
    );
}

#[test]
fn overlapping_span_features_follow_the_first_span() {
    use rndr_core::{FontFeature, TextSpan};
    let engine = bundled();
    let style = inter(16.0).feature(FontFeature::on(b"pnum"));
    let ink = Color::rgb(1.0, 1.0, 1.0);
    let first = TextSpan::new(0, 4, ink).feature(FontFeature::on(b"tnum"));
    let later = TextSpan::new(2, 4, ink).feature(FontFeature::on(b"pnum"));
    let alone = digits_width(&engine, "1111", &style, std::slice::from_ref(&first));
    let overlapped = digits_width(&engine, "1111", &style, &[first, later]);
    assert!((alone - overlapped).abs() < 0.01, "{alone} vs {overlapped}");
}

#[test]
fn features_and_axes_are_part_of_the_layout_cache_key() {
    use rndr_core::{FontAxis, FontFeature};
    let engine = bundled();
    let style = inter(16.0);
    engine.layout("2024", &style, &[], f32::INFINITY);
    let once = engine.shape_count();
    engine.layout(
        "2024",
        &style.clone().feature(FontFeature::on(b"tnum")),
        &[],
        f32::INFINITY,
    );
    let featured = engine.shape_count();
    assert!(featured > once);
    engine.layout(
        "2024",
        &style.clone().axis(FontAxis::new(b"wght", 650.0)),
        &[],
        f32::INFINITY,
    );
    assert!(engine.shape_count() > featured);
    engine.layout(
        "2024",
        &style.axis(FontAxis::new(b"wght", 650.0)),
        &[],
        f32::INFINITY,
    );
    assert_eq!(engine.shape_count(), featured + 1);
}

#[test]
fn an_icon_scalar_is_a_coverage_glyph_that_scales_with_the_font() {
    let engine = bundled();
    let text = format!("A{}", Icon::Check.scalar());
    let small = engine.layout(&text, &inter(16.0), &[], f32::INFINITY);
    let icon = small
        .glyphs
        .iter()
        .find(|glyph| glyph.ch == Icon::Check.scalar())
        .expect("icon");
    assert_eq!(icon.atlas, 0, "icons tint through the coverage atlas");
    assert!(icon.w > 8.0 && icon.w < 24.0, "{}", icon.w);
    let big = engine.layout(&text, &inter(32.0), &[], f32::INFINITY);
    let grown = big
        .glyphs
        .iter()
        .find(|glyph| glyph.ch == Icon::Check.scalar())
        .expect("scaled icon");
    assert!(grown.w > icon.w * 1.6, "{} vs {}", grown.w, icon.w);
    let tinted = engine.layout(
        &text,
        &inter(16.0),
        &[TextSpan::new(0, text.len(), Color::rgb(0.2, 0.4, 0.8))],
        f32::INFINITY,
    );
    let colored = tinted
        .glyphs
        .iter()
        .find(|glyph| glyph.ch == Icon::Check.scalar())
        .expect("tinted icon");
    assert_eq!(colored.color, Some(Color::rgb(0.2, 0.4, 0.8)));
}

#[test]
fn an_inline_icon_reserves_its_em_and_centres_on_the_cap_height() {
    let engine = bundled();
    let text = format!("{} Today", Icon::ChevronDown.scalar());
    let layout = engine.layout(&text, &inter(13.0), &[], f32::INFINITY);
    let icon = layout
        .glyphs
        .iter()
        .find(|g| g.ch == Icon::ChevronDown.scalar())
        .expect("icon");
    let t = layout.glyphs.iter().find(|g| g.ch == 'T').expect("T");
    assert!(t.x >= icon.x + icon.w, "icon {icon:?} overlaps {t:?}");
    let cap_mid = t.y + t.h / 2.0;
    let icon_mid = icon.y + icon.h / 2.0;
    assert!((icon_mid - cap_mid).abs() <= 1.0, "{icon_mid} vs {cap_mid}");
    // Text without icons still shapes once with its authored tracking.
    let plain = engine.layout("Today", &inter(13.0), &[], f32::INFINITY);
    assert_eq!(plain.glyphs[0].x, 0.0);
}

#[test]
fn retina_explicit_line_boxes_keep_logical_height() {
    let engine = ParleyText::bundled();
    let style = rndr_core::TextStyle {
        family: "monospace".into(),
        size: 13.,
        line_height: Some(20. / 13.),
        ..Default::default()
    };
    for scale in [1., 1.25, 2., 3.] {
        engine.set_pixels_per_point(scale);
        for (text, count) in [("let value = 42;", 1), ("one\ntwo", 2)] {
            let layout = engine.layout(text, &style, &[], f32::INFINITY);
            assert_eq!(layout.lines.len(), count);
            assert!(
                (layout.height - count as f32 * 20.).abs() < 0.02,
                "logical height at scale {scale}: {}",
                layout.height
            );
            let measured = engine.measure(text, &style, &[], f32::INFINITY);
            assert!((measured.height - layout.height).abs() < 0.01);
        }
    }
}

#[test]
fn bundled_generic_monospace_has_equal_advances_without_system_fonts() {
    let engine = ParleyText::bundled();
    let style = rndr_core::TextStyle {
        family: "monospace".into(),
        size: 13.,
        ..Default::default()
    };
    for scale in [1., 2.] {
        engine.set_pixels_per_point(scale);
        let narrow = engine.measure("iiiiiiii", &style, &[], f32::INFINITY);
        let wide = engine.measure("WWWWWWWW", &style, &[], f32::INFINITY);
        assert!(
            (narrow.width - wide.width).abs() < 0.01,
            "generic code face must be fixed pitch: {narrow:?} {wide:?}"
        );
    }
}

#[cfg(feature = "svg")]
#[test]
fn icons_rasterize_from_their_source_at_the_drawn_size() {
    let ch = Icon::Search.scalar();
    let px = 40;
    let vector = super::shape::icon_pixels(ch, px).unwrap();
    assert_eq!(vector.len(), (px * px) as usize);
    let edges = vector.iter().filter(|a| **a > 0 && **a < 255).count();
    assert!(
        edges > 40,
        "anti-aliased edges, not a blocky upscale: {edges}"
    );
    // Drawn from the vector, not the 16px atlas scaled up.
    assert_ne!(Some(vector), rndr_paint::icon_coverage(ch, px));
    for icon in [Icon::Plus, Icon::Ellipsis, Icon::PanelLeft, Icon::Search] {
        assert!(super::shape::icon_pixels(icon.scalar(), 32)
            .unwrap()
            .iter()
            .any(|a| *a > 200));
    }
}
