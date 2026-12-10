//! Parley layout turned into [`TextLayout`] glyphs. Rasterization goes through swash.

use parley::style::{FontFamily, StyleProperty};
use parley::{Affinity, Alignment, AlignmentOptions, Cursor, PositionedLayoutItem};
use rndr_core::{
    Color, FontStyle, PlacedGlyph, TextAlign, TextHighlight, TextLayout, TextLine, TextSpan,
    TextStyle,
};
use rndr_paint::Path;
use swash::scale::image::Content;
use swash::scale::outline::Outline;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Angle, Format, Transform, Vector, Verb};
use swash::FontRef;

use super::atlas::{GlyphKey, Inserted, SUBPIXEL_BINS};
use super::State;

pub(super) struct Shaped {
    pub layout: TextLayout,
    pub keys: Vec<GlyphKey>,
}

pub(super) fn shape_text(
    state: &mut State,
    text: &str,
    style: &TextStyle,
    runs: &[TextSpan],
    max_width: f32,
) -> Shaped {
    for _ in 0..4 {
        let coverage_gen = state.coverage.generation();
        let color_gen = state.color_generation();
        state.coverage.begin_build();
        if let Some(color) = &mut state.color {
            color.begin_build();
        }
        let shaped = shape_once(state, text, style, runs, max_width);
        if state.coverage.generation() == coverage_gen && state.color_generation() == color_gen {
            return shaped;
        }
        // A grow dropped the shelf. The line cache's UVs are stale.
        state.invalidate_lines();
    }
    shape_once(state, text, style, runs, max_width)
}

fn shape_once(
    state: &mut State,
    text: &str,
    style: &TextStyle,
    runs: &[TextSpan],
    max_width: f32,
) -> Shaped {
    let scale = state.scale;
    let css = state.family_css(&style.family);
    let family_runs: Vec<(usize, usize, String)> = runs
        .iter()
        .filter_map(|run| {
            let end = run.end.min(text.len());
            let start = run.start.min(end);
            if start >= end {
                return None;
            }
            run.family
                .as_ref()
                .map(|family| (start, end, state.family_css(family)))
        })
        .collect();
    let max_px = if max_width.is_finite() && max_width > 0.0 {
        Some(max_width * scale)
    } else {
        None
    };
    // Icon scalars shape as the fallback face's notdef, usually narrower than
    // the one-em sprite drawn for them. A second pass reserves the full em so
    // the sprite never overlaps its neighbours and carets match the ink.
    let mut icon_room: Vec<(std::ops::Range<usize>, f32)> = Vec::new();
    let mut parley_layout = loop {
        let mut builder = state
            .layout_cx
            .ranged_builder(&mut state.font_cx, text, scale, false);
        builder.push_default(StyleProperty::FontFamily(FontFamily::Source(
            std::borrow::Cow::Owned(css.clone()),
        )));
        builder.push_default(StyleProperty::FontSize(style.size));
        builder.push_default(StyleProperty::FontWeight(parley::FontWeight::new(
            style.weight as f32,
        )));
        builder.push_default(StyleProperty::FontStyle(match style.style {
            FontStyle::Italic => parley::FontStyle::Italic,
            FontStyle::Normal => parley::FontStyle::Normal,
        }));
        if style.letter_spacing != 0.0 {
            builder.push_default(StyleProperty::LetterSpacing(style.letter_spacing));
        }
        push_line_height(&mut builder, style);
        push_font_settings(&mut builder, &style.features, &style.axes, None);
        for run in runs {
            let end = run.end.min(text.len());
            let start = run.start.min(end);
            if start >= end {
                continue;
            }
            if let Some(weight) = run.weight {
                builder.push(
                    StyleProperty::FontWeight(parley::FontWeight::new(weight as f32)),
                    start..end,
                );
            }
            if run.italic {
                builder.push(
                    StyleProperty::FontStyle(parley::FontStyle::Italic),
                    start..end,
                );
            }
        }
        push_span_settings(&mut builder, text.len(), style, runs);
        for (start, end, family) in &family_runs {
            builder.push(
                StyleProperty::FontFamily(FontFamily::Source(std::borrow::Cow::Owned(
                    family.clone(),
                ))),
                *start..*end,
            );
        }
        for (range, spacing) in &icon_room {
            builder.push(StyleProperty::LetterSpacing(*spacing), range.clone());
        }
        let mut layout = builder.build(text);
        layout.break_all_lines(max_px);
        if !icon_room.is_empty() || !text.chars().any(rndr_core::is_icon_scalar) {
            break layout;
        }
        icon_room = icon_deficits(&layout, text, style.letter_spacing, scale);
        if icon_room.is_empty() {
            break layout;
        }
    };
    let align = if max_px.is_some() {
        match style.align {
            TextAlign::Start => Alignment::Start,
            TextAlign::Center => Alignment::Center,
            TextAlign::End => Alignment::End,
        }
    } else {
        Alignment::Start
    };
    parley_layout.align(align, AlignmentOptions::default());

    let mut glyphs = Vec::new();
    let mut lines = Vec::new();
    let mut keys = Vec::new();
    for line in parley_layout.lines() {
        let metrics = line.metrics();
        let range = line.text_range();
        let mut indexes = vec![range.start, range.end];
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            for cluster in glyph_run.run().visual_clusters() {
                let text_range = cluster.text_range();
                indexes.push(text_range.start);
                indexes.push(text_range.end);
            }
        }
        indexes.sort_unstable();
        indexes.dedup();
        let mut edges = Vec::with_capacity(indexes.len());
        let line_top = f64::from(metrics.block_min_coord);
        let line_bottom = line_top + f64::from(metrics.line_height.max(0.0));
        for index in indexes {
            // Downstream at a soft-wrap boundary sits at x=0 on the next
            // line. Upstream keeps that boundary on this line's end.
            // A hard break ignores affinity and still draws the following
            // byte on the next line; that stop is omitted here so a click
            // in this line's left padding cannot select the next line.
            let affinity = if index == range.end && index != range.start {
                Affinity::Upstream
            } else {
                Affinity::Downstream
            };
            let cursor = Cursor::from_byte_index(&parley_layout, index, affinity);
            let caret = cursor.geometry(&parley_layout, 1.0);
            let mid = (caret.y0 + caret.y1) * 0.5;
            if mid < line_top - 0.5 || mid >= line_bottom - 0.5 {
                continue;
            }
            edges.push((index, (caret.x0 as f32) / scale));
        }
        if edges.is_empty() {
            edges.push((range.start, 0.0));
        }
        let mut decoration = None;
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let run = glyph_run.run();
            let font = run.font().clone();
            let px_size = run.font_size();
            let synth = ink_synth(run.synthesis(), px_size);
            let mut icon_drop = None;
            if decoration.is_none() {
                let metrics = run.font_metrics();
                decoration = Some((metrics.underline_size, metrics.underline_offset));
            }
            let coords: Vec<i16> = run
                .normalized_coords()
                .iter()
                .map(|c| c.to_bits())
                .collect();
            let mut positioned = glyph_run.positioned_glyphs();
            for cluster in run.visual_clusters() {
                let text_range = cluster.text_range();
                let ch = text
                    .get(text_range.clone())
                    .and_then(|slice| slice.chars().next())
                    .unwrap_or('\u{FFFD}');
                let color = span_color(runs, text_range.start);
                let weight = span_weight(runs, text_range.start).unwrap_or(style.weight);
                let face = span_face(runs, text_range.start);
                let icon = text.get(text_range.clone()).is_some_and(|slice| {
                    slice.chars().count() == 1 && rndr_core::is_icon_scalar(ch)
                });
                let mut icon_pen = None;
                for _glyph in cluster.glyphs() {
                    let Some(glyph) = positioned.next() else {
                        break;
                    };
                    if icon {
                        if icon_pen.is_none() {
                            icon_pen = Some((glyph.x, glyph.y));
                        }
                        continue;
                    }
                    if let Some(placed) = raster_glyph(
                        state,
                        GlyphPaint {
                            font: &font,
                            coords: &coords,
                            glyph_id: glyph.id,
                            px_size,
                            x_px: glyph.x,
                            baseline_px: glyph.y,
                            scale,
                            start: text_range.start,
                            end: text_range.end,
                            ch,
                            color,
                            weight,
                            face,
                            synth,
                        },
                        &mut keys,
                    ) {
                        glyphs.push(placed);
                    }
                }
                if let Some((x_px, baseline_px)) = icon_pen {
                    let drop =
                        *icon_drop.get_or_insert_with(|| icon_cap_drop(&font, &coords, px_size));
                    if let Some(placed) = raster_icon(
                        state,
                        ch,
                        px_size,
                        x_px,
                        baseline_px + drop,
                        scale,
                        text_range.start,
                        text_range.end,
                        color,
                        weight,
                        face,
                        synth,
                        &mut keys,
                    ) {
                        glyphs.push(placed);
                    }
                }
            }
        }
        let width = metrics.advance / scale;
        let (underline_thickness, underline_offset) = underline_metrics(decoration, style, scale);
        lines.push(TextLine {
            start: range.start,
            end: range.end,
            y: metrics.block_min_coord / scale,
            h: metrics.line_height.max(0.0) / scale,
            width,
            baseline: (metrics.baseline - metrics.block_min_coord) / scale,
            underline_thickness,
            underline_offset,
            edges,
        });
    }
    if lines.is_empty() {
        let h = style
            .line_box()
            .unwrap_or_else(|| (style.size * 1.2).max(1.0));
        let thickness = (style.size / 18.0).max(0.0);
        lines.push(TextLine {
            start: 0,
            end: 0,
            y: 0.0,
            h,
            width: 0.0,
            baseline: h * 0.8,
            underline_thickness: thickness,
            underline_offset: thickness,
            edges: vec![(0, 0.0)],
        });
    }
    let width = parley_layout.width() / scale;
    // Parley reports device pixels; TextLayout and its line boxes use points.
    let height = (parley_layout.height() / scale)
        .max(lines.iter().map(|line| line.y + line.h).fold(0.0, f32::max));
    let mut layout = TextLayout::shaped(glyphs, lines, width, height);
    apply_paragraph_spacing(&mut layout, text, style.paragraph_spacing);
    for span in runs {
        let Some(color) = span.highlight else {
            continue;
        };
        for selection in layout.selection_boxes(span.start, span.end) {
            layout.highlights.push(TextHighlight {
                x: selection.x,
                y: selection.y,
                w: selection.w,
                h: selection.h,
                color,
            });
        }
    }
    Shaped { layout, keys }
}

struct GlyphPaint<'a> {
    font: &'a parley::FontData,
    coords: &'a [i16],
    glyph_id: u32,
    px_size: f32,
    x_px: f32,
    baseline_px: f32,
    scale: f32,
    start: usize,
    end: usize,
    ch: char,
    color: Option<Color>,
    weight: u16,
    face: u8,
    synth: InkSynth,
}

fn raster_glyph(
    state: &mut State,
    paint: GlyphPaint<'_>,
    keys: &mut Vec<GlyphKey>,
) -> Option<PlacedGlyph> {
    let GlyphPaint {
        font,
        coords,
        glyph_id,
        px_size,
        x_px,
        baseline_px,
        scale,
        start,
        end,
        ch,
        color,
        weight,
        face,
        synth,
    } = paint;
    let paint_at = PlacedInk {
        x_px,
        baseline_px,
        scale,
        start,
        end,
        ch,
        color,
        weight,
        face,
    };
    let Ok(id) = u16::try_from(glyph_id) else {
        return None;
    };
    let bytes = font.data.as_ref();
    let frac = x_px - x_px.floor();
    let bin = ((frac * f32::from(SUBPIXEL_BINS)) as u8).min(SUBPIXEL_BINS - 1);
    let font_key = font_id(font) ^ coords_key(coords);
    let size_bits = px_size.to_bits();
    // The line cache only keeps two frames. The pixels stay, so a hide/show or
    // a scroll back reuses the slot instead of running swash again.
    if let Some(hit) = state
        .coverage
        .resident(glyph_key(font_key, glyph_id, size_bits, bin, false, synth))
    {
        keys.push(hit.key);
        return Some(place_glyph(hit, &paint_at, false));
    }
    if let Some(hit) = state
        .color
        .as_mut()
        .and_then(|atlas| atlas.resident(glyph_key(font_key, glyph_id, size_bits, 0, true, synth)))
    {
        keys.push(hit.key);
        return Some(place_glyph(hit, &paint_at, true));
    }
    state.rasters = state.rasters.wrapping_add(1);
    let sources = [
        Source::ColorBitmap(StrikeWith::BestFit),
        Source::ColorOutline(0),
        Source::Outline,
    ];
    // Probe at a zero offset so a color bitmap is recognized before a mask
    // is shifted into a subpixel bin.
    let probe = {
        let font_ref = FontRef::from_index(bytes, font.index as usize)?;
        let mut scaler = scaler_for(&mut state.scale_cx, font_ref, px_size, coords);
        render_mask(&mut scaler, &sources, id, 0.0, synth)?
    };
    let color_glyph = probe.content == Content::Color;
    let bin = if color_glyph { 0 } else { bin };
    let offset = if color_glyph {
        0.0
    } else {
        f32::from(bin) / f32::from(SUBPIXEL_BINS)
    };
    let image = if offset == 0.0 {
        probe
    } else {
        let font_ref = FontRef::from_index(bytes, font.index as usize)?;
        let mut scaler = scaler_for(&mut state.scale_cx, font_ref, px_size, coords);
        render_mask(&mut scaler, &sources, id, offset, synth)?
    };
    let width = image.placement.width;
    let height = image.placement.height;
    if width == 0 || height == 0 {
        return None;
    }
    let key = glyph_key(font_key, glyph_id, size_bits, bin, color_glyph, synth);
    let atlas = if color_glyph {
        state.color_for_glyph()
    } else {
        &mut state.coverage
    };
    let ink = match atlas.insert(
        key,
        width,
        height,
        image.placement.left,
        image.placement.top,
        &image.data,
    ) {
        Inserted::Ready(ink) => ink,
        Inserted::Grew | Inserted::Skip => return None,
    };
    keys.push(ink.key);
    Some(place_glyph(ink, &paint_at, color_glyph))
}

struct PlacedInk {
    x_px: f32,
    baseline_px: f32,
    scale: f32,
    start: usize,
    end: usize,
    ch: char,
    color: Option<Color>,
    weight: u16,
    face: u8,
}

const ICON_FONT_KEY: u64 = 0xA11C_E100;

/// Extra letter spacing, in points, that widens each icon cluster to one em.
fn icon_deficits(
    layout: &parley::Layout<()>,
    text: &str,
    letter_spacing: f32,
    scale: f32,
) -> Vec<(std::ops::Range<usize>, f32)> {
    let mut out = Vec::new();
    for line in layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let run = glyph_run.run();
            let em = run.font_size();
            for cluster in run.visual_clusters() {
                let range = cluster.text_range();
                let icon = text.get(range.clone()).is_some_and(|s| {
                    s.chars().count() == 1 && s.chars().all(rndr_core::is_icon_scalar)
                });
                let deficit = (em + letter_spacing * scale - cluster.advance()) / scale;
                if icon && deficit > 0.01 {
                    out.push((range, letter_spacing + deficit));
                }
            }
        }
    }
    out
}

/// Downward shift, in pixels, that centres a one-em icon sprite on the cap
/// height instead of hanging it from the em top.
fn icon_cap_drop(font: &parley::FontData, coords: &[i16], px_size: f32) -> f32 {
    let cap = FontRef::from_index(font.data.as_ref(), font.index as usize)
        .map(|f| {
            let m = f.metrics(coords);
            m.cap_height / f32::from(m.units_per_em.max(1))
        })
        .filter(|cap| *cap > 0.2 && *cap < 1.0)
        .unwrap_or(0.7);
    (px_size * (0.5 - cap / 2.0)).round()
}

/// Icon coverage at exactly `px` square: rasterized from the Lucide source
/// when SVG support is built in, so icons stay crisp at any size and scale.
pub(super) fn icon_pixels(ch: char, px: u32) -> Option<Vec<u8>> {
    #[cfg(feature = "svg")]
    if let Some(source) = rndr_paint::icon_svg(ch) {
        if let Ok(raster) = crate::decode_svg(source.as_bytes(), px, px) {
            if raster.width == px && raster.height == px {
                return Some(
                    raster
                        .rgba
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|p| p[3])
                        .collect(),
                );
            }
        }
    }
    rndr_paint::icon_coverage(ch, px)
}

#[allow(clippy::too_many_arguments)]
fn raster_icon(
    state: &mut State,
    ch: char,
    px_size: f32,
    x_px: f32,
    baseline_px: f32,
    scale: f32,
    start: usize,
    end: usize,
    color: Option<Color>,
    weight: u16,
    face: u8,
    synth: InkSynth,
    keys: &mut Vec<GlyphKey>,
) -> Option<PlacedGlyph> {
    let px = px_size.round().max(1.0) as u32;
    let pixels = icon_pixels(ch, px)?;
    let key = glyph_key(ICON_FONT_KEY, ch as u32, px_size.to_bits(), 0, false, synth);
    if let Some(hit) = state.coverage.resident(key) {
        keys.push(hit.key);
        return Some(place_glyph(
            hit,
            &PlacedInk {
                x_px,
                baseline_px,
                scale,
                start,
                end,
                ch,
                color,
                weight,
                face,
            },
            false,
        ));
    }
    let ink = match state.coverage.insert(key, px, px, 0, px as i32, &pixels) {
        Inserted::Ready(ink) => ink,
        Inserted::Grew | Inserted::Skip => return None,
    };
    keys.push(ink.key);
    Some(place_glyph(
        ink,
        &PlacedInk {
            x_px,
            baseline_px,
            scale,
            start,
            end,
            ch,
            color,
            weight,
            face,
        },
        false,
    ))
}

fn place_glyph(ink: super::atlas::Ink, at: &PlacedInk, color_glyph: bool) -> PlacedGlyph {
    let scale = if at.scale.is_finite() && at.scale > 0.0 {
        at.scale
    } else {
        1.0
    };
    let pen_x = at.x_px.floor() + ink.left as f32;
    let pen_y = at.baseline_px.round() - ink.top as f32;
    PlacedGlyph {
        start: at.start,
        end: at.end,
        ch: at.ch,
        x: pen_x / scale,
        y: pen_y / scale,
        w: ink.width as f32 / scale,
        h: ink.height as f32 / scale,
        uv: ink.uv,
        color: at.color,
        face: at.face,
        weight: at.weight,
        atlas: u8::from(color_glyph),
    }
}

#[derive(Clone, Copy)]
struct InkSynth {
    embolden: f32,
    skew: f32,
}

fn ink_synth(synthesis: parley::fontique::Synthesis, px_size: f32) -> InkSynth {
    let embolden = if synthesis.embolden() {
        (px_size / 24.0).max(0.0)
    } else {
        0.0
    };
    let skew = synthesis
        .skew()
        .filter(|angle| angle.is_finite())
        .unwrap_or(0.0);
    InkSynth { embolden, skew }
}

fn push_line_height(builder: &mut parley::RangedBuilder<'_, ()>, style: &TextStyle) {
    let Some(box_h) = style.line_box() else {
        return;
    };
    let factor = box_h / style.size;
    builder.push_default(StyleProperty::LineHeight(
        parley::LineHeight::FontSizeRelative(factor),
    ));
}

// Parley replaces, rather than merges, a range's settings, so a span's list
// carries the style's settings first.
/// Pushes span feature and axis settings, the first span containing a byte
/// winning where spans overlap, as for span colour.
fn push_span_settings(
    builder: &mut parley::RangedBuilder<'_, ()>,
    len: usize,
    style: &TextStyle,
    runs: &[rndr_core::TextSpan],
) {
    let settled = |run: &rndr_core::TextSpan| run.features.is_empty() && run.axes.is_empty();
    if runs.iter().all(settled) {
        return;
    }
    let mut cuts: Vec<usize> = runs
        .iter()
        .flat_map(|run| {
            let end = run.end.min(len);
            [run.start.min(end), end]
        })
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let Some(run) = runs
            .iter()
            .find(|run| start >= run.start && start < run.end)
        else {
            continue;
        };
        if settled(run) {
            continue;
        }
        let features: Vec<_> = style
            .features
            .iter()
            .chain(&run.features)
            .copied()
            .collect();
        let axes: Vec<_> = style.axes.iter().chain(&run.axes).copied().collect();
        push_font_settings(builder, &features, &axes, Some(start..end));
    }
}

fn push_font_settings(
    builder: &mut parley::RangedBuilder<'_, ()>,
    features: &[rndr_core::FontFeature],
    axes: &[rndr_core::FontAxis],
    range: Option<std::ops::Range<usize>>,
) {
    use parley::style::{FontFeatures, FontVariations};
    use parley::{FontFeature, FontVariation};
    let features: Vec<FontFeature> = features
        .iter()
        .map(|feature| FontFeature::new(parley::setting::Tag::new(&feature.tag), feature.value))
        .collect();
    let axes: Vec<FontVariation> = axes
        .iter()
        .filter(|axis| axis.value.is_finite())
        .map(|axis| FontVariation::new(parley::setting::Tag::new(&axis.tag), axis.value))
        .collect();
    let mut push = |property: StyleProperty<'_, ()>| match &range {
        Some(range) => builder.push(property, range.clone()),
        None => builder.push_default(property),
    };
    if !features.is_empty() || range.is_some() {
        push(StyleProperty::FontFeatures(FontFeatures::List(
            features.into(),
        )));
    }
    if !axes.is_empty() || range.is_some() {
        push(StyleProperty::FontVariations(FontVariations::List(
            axes.into(),
        )));
    }
}

fn underline_metrics(decoration: Option<(f32, f32)>, style: &TextStyle, scale: f32) -> (f32, f32) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let fallback = (style.size / 18.0).max(0.0);
    let Some((size, offset)) = decoration else {
        return (fallback, fallback);
    };
    let thickness = if size.is_finite() && size > 0.0 {
        size / scale
    } else {
        fallback
    };
    let down = if offset.is_finite() {
        -offset / scale
    } else {
        thickness
    };
    (thickness, down)
}

fn glyph_key(
    font: u64,
    glyph: u32,
    size_bits: u32,
    bin: u8,
    color: bool,
    synth: InkSynth,
) -> GlyphKey {
    GlyphKey {
        font,
        glyph,
        size_bits,
        bin,
        color,
        embolden_bits: synth.embolden.to_bits(),
        skew_bits: synth.skew.to_bits(),
    }
}

fn render_mask(
    scaler: &mut swash::scale::Scaler<'_>,
    sources: &[Source],
    id: u16,
    offset: f32,
    synth: InkSynth,
) -> Option<swash::scale::image::Image> {
    let mut render = Render::new(sources);
    render
        .format(Format::Alpha)
        .offset(Vector::new(offset, 0.0));
    if synth.embolden != 0.0 {
        render.embolden(synth.embolden);
    }
    if synth.skew != 0.0 {
        render.transform(Some(skew_transform(synth.skew)));
    }
    render.render(scaler, id)
}

fn synthesize_outline(outline: &mut Outline, synth: InkSynth) {
    if synth.embolden != 0.0 {
        outline.embolden(synth.embolden, synth.embolden);
    }
    if synth.skew != 0.0 {
        let transform = skew_transform(synth.skew);
        outline.transform(&transform);
    }
}

fn skew_transform(degrees: f32) -> Transform {
    Transform::skew(Angle::from_degrees(degrees), Angle::from_degrees(0.0))
}

fn scaler_for<'a>(
    scale_cx: &'a mut ScaleContext,
    font: FontRef<'a>,
    px_size: f32,
    coords: &[i16],
) -> swash::scale::Scaler<'a> {
    // Always set: the context keeps the last glyph's coordinates, so leaving
    // them alone draws a regular glyph at the previous one's weight.
    scale_cx
        .builder(font)
        .size(px_size.max(0.0))
        .hint(false)
        .normalized_coords(coords)
        .build()
}

fn font_id(font: &parley::FontData) -> u64 {
    let ptr = font.data.as_ref().as_ptr() as u64;
    ptr ^ (u64::from(font.index) << 48)
}

// Variable-font coordinates change the outline, so masks key on them too.
fn coords_key(coords: &[i16]) -> u64 {
    use std::hash::{Hash, Hasher};
    if coords.is_empty() {
        return 0;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    coords.hash(&mut hasher);
    hasher.finish()
}

fn apply_paragraph_spacing(layout: &mut TextLayout, text: &str, gap: f32) {
    if gap == 0.0 {
        return;
    }
    let mut extra = 0.0f32;
    let ranges: Vec<(usize, usize, f32)> = layout
        .lines
        .iter()
        .map(|line| {
            if line.start > 0 && text.as_bytes().get(line.start - 1) == Some(&b'\n') {
                extra += gap;
            }
            (line.start, line.end, extra)
        })
        .collect();
    if extra == 0.0 {
        return;
    }
    for (line, (_, _, shift)) in layout.lines.iter_mut().zip(ranges.iter()) {
        line.y += *shift;
    }
    for glyph in &mut layout.glyphs {
        if let Some((_, _, shift)) = ranges
            .iter()
            .rev()
            .find(|(start, end, _)| glyph.start >= *start && glyph.start < *end)
        {
            glyph.y += *shift;
        }
    }
    layout.height += extra;
}

fn span_color(spans: &[TextSpan], index: usize) -> Option<Color> {
    spans
        .iter()
        .find(|span| index >= span.start && index < span.end)
        .map(|span| span.color)
}

fn span_face(spans: &[TextSpan], index: usize) -> u8 {
    spans
        .iter()
        .find(|span| index >= span.start && index < span.end)
        .map(|span| span.face)
        .unwrap_or(0)
}

fn span_weight(spans: &[TextSpan], index: usize) -> Option<u16> {
    spans
        .iter()
        .find(|span| index >= span.start && index < span.end)
        .and_then(|span| span.weight)
}

impl State {
    pub(super) fn family_css(&self, family: &str) -> String {
        let primary = if family.is_empty() || family == "bitmap" {
            "Inter"
        } else {
            family
        };
        let mut names: Vec<&str> = Vec::new();
        names.push(primary);
        if let Some(list) = self
            .fallbacks
            .get(primary)
            .or_else(|| self.fallbacks.get(family))
        {
            for name in list {
                if name != "bitmap" && !names.contains(&name.as_str()) {
                    names.push(name);
                }
            }
        }
        for name in DEFAULT_FALLBACKS {
            if !names.contains(name) {
                names.push(name);
            }
        }
        let mut css = names.join(", ");
        css.push_str(", sans-serif, emoji");
        css
    }
}

const DEFAULT_FALLBACKS: &[&str] = &[
    "Inter",
    "Noto Sans Arabic",
    "Noto Sans CJK SC",
    "Noto Sans JP",
    "Noto Sans SC",
    "Noto Color Emoji",
];

/// Outlines in local units. `None` when a visible glyph has no outline, so the
/// caller can keep the atlas sprites for the whole run.
pub(super) fn outline_glyphs(
    state: &mut State,
    source: &rndr_paint::TextSource,
) -> Vec<(Path, Color)> {
    outline_run(state, source).unwrap_or_default()
}

fn outline_run(state: &mut State, source: &rndr_paint::TextSource) -> Option<Vec<(Path, Color)>> {
    let text = source.text.as_str();
    let style = &source.style;
    let runs = source.spans.as_slice();
    let scale = state.scale;
    let css = state.family_css(&style.family);
    let family_runs: Vec<(usize, usize, String)> = runs
        .iter()
        .filter_map(|run| {
            let end = run.end.min(text.len());
            let start = run.start.min(end);
            if start >= end {
                return None;
            }
            run.family
                .as_ref()
                .map(|family| (start, end, state.family_css(family)))
        })
        .collect();
    let mut builder = state
        .layout_cx
        .ranged_builder(&mut state.font_cx, text, scale, false);
    builder.push_default(StyleProperty::FontFamily(FontFamily::Source(
        std::borrow::Cow::Owned(css),
    )));
    builder.push_default(StyleProperty::FontSize(style.size));
    builder.push_default(StyleProperty::FontWeight(parley::FontWeight::new(
        style.weight as f32,
    )));
    builder.push_default(StyleProperty::FontStyle(match style.style {
        FontStyle::Italic => parley::FontStyle::Italic,
        FontStyle::Normal => parley::FontStyle::Normal,
    }));
    if style.letter_spacing != 0.0 {
        builder.push_default(StyleProperty::LetterSpacing(style.letter_spacing));
    }
    push_line_height(&mut builder, style);
    push_font_settings(&mut builder, &style.features, &style.axes, None);
    for run in runs {
        let end = run.end.min(text.len());
        let start = run.start.min(end);
        if start >= end {
            continue;
        }
        if let Some(weight) = run.weight {
            builder.push(
                StyleProperty::FontWeight(parley::FontWeight::new(weight as f32)),
                start..end,
            );
        }
        if run.italic {
            builder.push(
                StyleProperty::FontStyle(parley::FontStyle::Italic),
                start..end,
            );
        }
    }
    push_span_settings(&mut builder, text.len(), style, runs);
    for (start, end, family) in family_runs {
        builder.push(
            StyleProperty::FontFamily(FontFamily::Source(std::borrow::Cow::Owned(family))),
            start..end,
        );
    }
    let mut parley_layout = builder.build(text);
    let max_px = if source.max_width.is_finite() && source.max_width > 0.0 {
        Some(source.max_width * scale)
    } else {
        None
    };
    parley_layout.break_all_lines(max_px);
    let align = if max_px.is_some() {
        match style.align {
            TextAlign::Start => Alignment::Start,
            TextAlign::Center => Alignment::Center,
            TextAlign::End => Alignment::End,
        }
    } else {
        Alignment::Start
    };
    parley_layout.align(align, AlignmentOptions::default());

    let mut extra = 0.0f32;
    let mut shifts = Vec::new();
    for line in parley_layout.lines() {
        let range = line.text_range();
        if range.start > 0 && text.as_bytes().get(range.start - 1) == Some(&b'\n') {
            extra += style.paragraph_spacing;
        }
        shifts.push((range.start, range.end, extra));
    }
    let px = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let mut out = Vec::new();
    for line in parley_layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let run = glyph_run.run();
            let font = run.font().clone();
            let px_size = run.font_size();
            let synth = ink_synth(run.synthesis(), px_size);
            let coords: Vec<i16> = run
                .normalized_coords()
                .iter()
                .map(|coord| coord.to_bits())
                .collect();
            let mut positioned = glyph_run.positioned_glyphs();
            for cluster in run.visual_clusters() {
                let text_range = cluster.text_range();
                let ch = text
                    .get(text_range.clone())
                    .and_then(|slice| slice.chars().next())
                    .unwrap_or('\u{FFFD}');
                // Icon masks are coverage sprites. A run that contains one keeps
                // those sprites instead of dropping the icon from the outlines.
                if text.get(text_range.clone()).is_some_and(|slice| {
                    slice.chars().count() == 1 && rndr_core::is_icon_scalar(ch)
                }) {
                    return None;
                }
                let foreground = span_color(runs, text_range.start).unwrap_or(source.color);
                let shift = shifts
                    .iter()
                    .rev()
                    .find(|(start, end, _)| text_range.start >= *start && text_range.start < *end)
                    .map(|(_, _, gap)| *gap)
                    .unwrap_or(0.0);
                for _glyph in cluster.glyphs() {
                    let Some(glyph) = positioned.next() else {
                        break;
                    };
                    if !push_glyph_outline(
                        state,
                        &font,
                        &coords,
                        glyph.id,
                        px_size,
                        glyph.x,
                        glyph.y,
                        px,
                        source.origin,
                        shift,
                        ch,
                        foreground,
                        synth,
                        &mut out,
                    ) {
                        return None;
                    }
                }
            }
        }
    }
    Some(out)
}

#[allow(clippy::too_many_arguments)]
fn push_glyph_outline(
    state: &mut State,
    font: &parley::FontData,
    coords: &[i16],
    glyph_id: u32,
    px_size: f32,
    pen_x: f32,
    pen_y: f32,
    scale: f32,
    origin: [f32; 2],
    shift_y: f32,
    ch: char,
    foreground: Color,
    synth: InkSynth,
    out: &mut Vec<(Path, Color)>,
) -> bool {
    let Ok(id) = u16::try_from(glyph_id) else {
        return ch.is_whitespace();
    };
    let bytes = font.data.as_ref();
    let Some(font_ref) = FontRef::from_index(bytes, font.index as usize) else {
        return ch.is_whitespace();
    };
    let palette = font_ref.color_palettes().next();
    let mut scaler = scaler_for(&mut state.scale_cx, font_ref, px_size, coords);
    if scaler.has_color_outlines() {
        if let Some(mut outline) = scaler.scale_color_outline(id) {
            // Color layers keep their palette. A missing oblique is a skew;
            // embolden is left to the coverage outline.
            synthesize_outline(
                &mut outline,
                InkSynth {
                    embolden: 0.0,
                    ..synth
                },
            );
            append_outline(
                &outline,
                pen_x,
                pen_y,
                scale,
                origin,
                shift_y,
                foreground,
                palette.as_ref(),
                out,
            );
            return true;
        }
    }
    if let Some(mut outline) = scaler.scale_outline(id) {
        if !outline.is_empty() {
            synthesize_outline(&mut outline, synth);
            append_outline(
                &outline, pen_x, pen_y, scale, origin, shift_y, foreground, None, out,
            );
        }
        return true;
    }
    ch.is_whitespace()
}

#[allow(clippy::too_many_arguments)]
fn append_outline(
    outline: &Outline,
    pen_x: f32,
    pen_y: f32,
    scale: f32,
    origin: [f32; 2],
    shift_y: f32,
    foreground: Color,
    palette: Option<&swash::ColorPalette<'_>>,
    out: &mut Vec<(Path, Color)>,
) {
    for index in 0..outline.len() {
        let Some(layer) = outline.get(index) else {
            continue;
        };
        let path = verbs_to_path(
            layer.points(),
            layer.verbs(),
            pen_x,
            pen_y,
            scale,
            origin,
            shift_y,
        );
        if path.is_empty() {
            continue;
        }
        let color = layer
            .color_index()
            .and_then(|slot| palette.map(|palette| palette_color(palette, slot)))
            .unwrap_or(foreground);
        out.push((path, color));
    }
}

fn palette_color(palette: &swash::ColorPalette<'_>, index: u16) -> Color {
    let [r, g, b, a] = palette.get(index);
    Color::rgba(
        // design-lint: Interpolate supplied text paint channels.
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        f32::from(a) / 255.0,
    )
}

fn verbs_to_path(
    points: &[swash::zeno::Point],
    verbs: &[Verb],
    pen_x: f32,
    pen_y: f32,
    scale: f32,
    origin: [f32; 2],
    shift_y: f32,
) -> Path {
    let mut cursor = 0usize;
    let mut path = Path::builder();
    let map = |point: swash::zeno::Point| {
        [
            origin[0] + (pen_x + point.x) / scale,
            origin[1] + shift_y + (pen_y - point.y) / scale,
        ]
    };
    for verb in verbs {
        let left = points.len().saturating_sub(cursor);
        match verb {
            Verb::MoveTo if left >= 1 => {
                path.move_to(map(points[cursor]));
                cursor += 1;
            }
            Verb::LineTo if left >= 1 => {
                path.line_to(map(points[cursor]));
                cursor += 1;
            }
            Verb::QuadTo if left >= 2 => {
                path.quad_to(map(points[cursor]), map(points[cursor + 1]));
                cursor += 2;
            }
            Verb::CurveTo if left >= 3 => {
                path.cubic_to(
                    map(points[cursor]),
                    map(points[cursor + 1]),
                    map(points[cursor + 2]),
                );
                cursor += 3;
            }
            Verb::Close => {
                path.close();
            }
            _ => break,
        }
    }
    path.build()
}
