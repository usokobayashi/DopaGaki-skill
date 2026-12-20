//! Stroke (vector) font: every glyph is a handful of polylines on a
//! 6 × 9 grid, drawn as thick segments into the quad batch.
//!
//! Why strokes instead of a raster font: there is no font engine in the
//! NDK-only stack and no TTF rasteriser dependency worth its size for the
//! ~45 glyphs a calculator needs. Monoline strokes stay legible at every
//! size, cost a few triangles per segment, and need no texture atlas.
//! Readability of digits / operators / a few Latin words is the priority;
//! this is a deliberate phase-2 trade-off (a raster font can replace it
//! behind the same `draw_text` API later).
//!
//! Glyph space: x ∈ [0, 6], y ∈ [0, 9], y up from the baseline.
//! Advance per character is 7 units (glyph box 6 + 1 spacing), so text is
//! effectively monospaced — which suits tabular calculator figures.

use crate::gl::{Batch, Color};

type Pt = (f32, f32);

/// One stroke of a glyph: either an explicit polyline, or an ellipse
/// (expanded to an octagon at draw time).
#[derive(Clone, Copy)]
enum StrokeDef {
    Line(&'static [Pt]),
    Oval(f32, f32, f32, f32), // centre x, centre y, radius x, radius y
}

const fn s(pts: &'static [Pt]) -> StrokeDef {
    StrokeDef::Line(pts)
}

const fn oval(cx: f32, cy: f32, rx: f32, ry: f32) -> StrokeDef {
    StrokeDef::Oval(cx, cy, rx, ry)
}

/// Maximum strokes in any glyph below.
const MAX_STROKES: usize = 3;

macro_rules! g {
    ($out:expr, $($st:expr),+ $(,)?) => {{
        let arr = [$($st),+];
        $out[..arr.len()].copy_from_slice(&arr);
        arr.len()
    }};
}

/// Write the strokes of `c` into `out`; returns the stroke count,
/// or 0 when the character has no glyph (it still advances).
fn glyph(c: char, out: &mut [StrokeDef; MAX_STROKES]) -> usize {
    match c {
        '0' => g!(out, oval(3.0, 4.5, 2.9, 4.5)),
        '1' => g!(out, s(&[(1.8, 6.8), (4.0, 9.0), (4.0, 0.0)]), s(&[(2.2, 0.0), (5.6, 0.0)])),
        '2' => g!(out, s(&[(0.2, 7.2), (1.2, 9.0), (4.8, 9.0), (5.9, 7.2), (5.9, 5.2), (0.2, 0.0), (5.9, 0.0)])),
        '3' => g!(out, s(&[(0.2, 7.6), (1.4, 9.0), (4.6, 9.0), (5.8, 7.4), (4.9, 5.0), (2.4, 4.7)]), s(&[(4.9, 5.0), (5.9, 2.2), (4.7, 0.2), (1.4, 0.0), (0.2, 1.4)]),),
        '4' => g!(out, s(&[(4.4, 0.0), (4.4, 9.0), (0.2, 2.6), (5.9, 2.6)])),
        '5' => g!(out, s(&[(5.6, 9.0), (0.6, 9.0), (0.6, 5.3), (4.7, 5.3), (5.9, 3.0), (4.9, 0.3), (1.2, 0.0), (0.2, 1.3)])),
        '6' => g!(out, s(&[(5.4, 8.6), (2.6, 9.0), (1.0, 6.6), (0.3, 2.6), (1.2, 0.4), (4.8, 0.0), (5.9, 1.8), (5.2, 4.2), (3.0, 5.2), (0.6, 4.0)])),
        '7' => g!(out, s(&[(0.2, 9.0), (5.9, 9.0), (2.6, 0.0)])),
        '8' => g!(out, oval(3.0, 6.8, 2.2, 2.2), oval(3.0, 2.6, 2.8, 2.6)),
        '9' => g!(out, s(&[(0.6, 0.4), (3.4, 0.0), (5.0, 2.4), (5.7, 6.4), (4.8, 8.6), (1.2, 9.0), (0.1, 7.2), (0.8, 4.8), (3.0, 3.8), (5.4, 5.0)])),
        '.' => g!(out, s(&[(3.0, 0.2), (3.0, 0.9)])),
        ',' => g!(out, s(&[(3.3, 1.3), (2.5, -0.7)])),
        '+' => g!(out, s(&[(3.0, 1.6), (3.0, 7.4)]), s(&[(0.6, 4.5), (5.4, 4.5)])),
        '-' | '−' => g!(out, s(&[(0.6, 4.5), (5.4, 4.5)])),
        '=' => g!(out, s(&[(0.6, 3.1), (5.4, 3.1)]), s(&[(0.6, 5.9), (5.4, 5.9)])),
        '^' => g!(out, s(&[(0.6, 5.6), (3.0, 8.6), (5.4, 5.6)])),
        '%' => g!(out, oval(1.5, 7.0, 1.3, 1.3), oval(4.5, 2.0, 1.3, 1.3), s(&[(5.4, 0.2), (0.6, 8.8)]),),
        '√' => g!(out, s(&[(0.1, 4.8), (1.7, 4.8), (3.1, 0.8), (4.9, 9.0), (6.0, 9.0)])),
        '×' => g!(out, s(&[(1.1, 2.1), (4.9, 6.9)]), s(&[(4.9, 2.1), (1.1, 6.9)])),
        '÷' => g!(out, s(&[(0.6, 4.5), (5.4, 4.5)]), s(&[(3.0, 7.1), (3.0, 7.7)]), s(&[(3.0, 1.3), (3.0, 1.9)]),),
        '⌫' => g!(out, s(&[(2.2, 1.2), (5.9, 1.2), (5.9, 7.8), (2.2, 7.8), (0.2, 4.5), (2.2, 1.2)]), s(&[(3.1, 3.2), (5.0, 5.8)]), s(&[(5.0, 3.2), (3.1, 5.8)]),),
        'A' => g!(out, s(&[(0.4, 0.0), (3.0, 9.0), (5.6, 0.0)]), s(&[(1.5, 3.4), (4.5, 3.4)])),
        'B' => g!(out, s(&[(0.6, 0.0), (0.6, 9.0), (3.9, 9.0), (5.3, 7.7), (3.9, 5.0), (0.6, 5.0)]), s(&[(3.9, 5.0), (5.5, 3.4), (5.2, 1.1), (3.9, 0.0), (0.6, 0.0)]),),
        'C' => g!(out, s(&[(5.7, 7.4), (4.2, 9.0), (1.9, 9.0), (0.4, 7.2), (0.4, 1.8), (1.9, 0.0), (4.2, 0.0), (5.7, 1.6)])),
        'D' => g!(out, s(&[(0.6, 0.0), (0.6, 9.0)]), s(&[(0.6, 9.0), (3.4, 9.0), (5.4, 6.9), (5.4, 2.1), (3.4, 0.0), (0.6, 0.0)]),),
        'E' => g!(out, s(&[(5.5, 9.0), (0.6, 9.0), (0.6, 0.0), (5.5, 0.0)]), s(&[(0.6, 4.7), (4.6, 4.7)]),),
        'F' => g!(out, s(&[(5.5, 9.0), (0.6, 9.0), (0.6, 0.0)]), s(&[(0.6, 4.7), (4.6, 4.7)])),
        'G' => g!(out, s(&[(5.7, 7.4), (4.2, 9.0), (1.9, 9.0), (0.4, 7.2), (0.4, 1.8), (1.9, 0.0), (4.6, 0.0), (5.9, 1.6), (5.9, 4.0), (3.6, 4.0)])),
        'H' => g!(out, s(&[(0.6, 0.0), (0.6, 9.0)]), s(&[(5.4, 0.0), (5.4, 9.0)]), s(&[(0.6, 4.5), (5.4, 4.5)]),),
        'I' => g!(out, s(&[(3.0, 0.0), (3.0, 9.0)]), s(&[(1.6, 9.0), (4.4, 9.0)]), s(&[(1.6, 0.0), (4.4, 0.0)]),),
        'L' => g!(out, s(&[(0.6, 9.0), (0.6, 0.0), (5.5, 0.0)])),
        'M' => g!(out, s(&[(0.4, 0.0), (0.4, 9.0), (3.0, 4.2), (5.6, 9.0), (5.6, 0.0)])),
        'N' => g!(out, s(&[(0.6, 0.0), (0.6, 9.0), (5.4, 0.0), (5.4, 9.0)])),
        'O' => g!(out, oval(3.0, 4.5, 2.8, 4.5)),
        'P' => g!(out, s(&[(0.6, 0.0), (0.6, 9.0), (4.1, 9.0), (5.5, 7.6), (4.1, 5.2), (0.6, 5.2)])),
        'R' => g!(out, s(&[(0.6, 0.0), (0.6, 9.0), (4.1, 9.0), (5.5, 7.6), (4.1, 5.2), (0.6, 5.2)]), s(&[(3.4, 5.2), (5.6, 0.0)]),),
        'S' => g!(out, s(&[(5.5, 7.9), (4.1, 9.0), (1.7, 9.0), (0.3, 7.6), (1.0, 5.6), (4.9, 3.9), (5.9, 2.1), (4.7, 0.2), (1.9, 0.0), (0.3, 1.1)])),
        'T' => g!(out, s(&[(0.4, 9.0), (5.6, 9.0)]), s(&[(3.0, 9.0), (3.0, 0.0)])),
        'U' => g!(out, s(&[(0.5, 9.0), (0.5, 2.1), (1.6, 0.0), (4.4, 0.0), (5.5, 2.1), (5.5, 9.0)])),
        'X' => g!(out, s(&[(0.5, 0.0), (5.5, 9.0)]), s(&[(5.5, 0.0), (0.5, 9.0)])),
        'r' => g!(out, s(&[(1.2, 0.0), (1.2, 6.0)]), s(&[(1.2, 3.9), (2.8, 6.0), (5.2, 6.0)])),
        'o' => g!(out, oval(3.0, 3.0, 2.7, 3.0)),
        'x' => g!(out, s(&[(0.8, 0.0), (5.2, 6.0)]), s(&[(5.2, 0.0), (0.8, 6.0)])),
        _ => 0,
    }
}
/// Advance width of one character at cap-height `size`, in design units.
pub fn advance(size: f32) -> f32 {
    size * (7.0 / 9.0)
}

/// Total width of `text` at cap-height `size`.
pub fn text_width(text: &str, size: f32) -> f32 {
    text.chars().count() as f32 * advance(size)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Draw `text` with its baseline at `y` (design units, y down). `x` is the
/// left / centre / right anchor depending on `align`. Returns the width.
pub fn draw_text(
    batch: &mut Batch,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    color: Color,
    align: Align,
) -> f32 {
    let w = text_width(text, size);
    let mut pen = match align {
        Align::Left => x,
        Align::Center => x - w / 2.0,
        Align::Right => x - w,
    };
    let scale = size / 9.0;
    let lw = (size * 0.115).max(0.7);
    for ch in text.chars() {
        if ch == '…' {
            // Ellipsis: three dots along the baseline.
            for i in 0..3 {
                let cx = pen + (1.2 + i as f32 * 1.8) * scale;
                batch.circle(cx, y - 0.45 * scale, 0.62 * scale, color);
            }
            pen += advance(size);
            continue;
        }
        let mut stroke_buf = [StrokeDef::Line(&[]); MAX_STROKES];
        let n_strokes = glyph(ch, &mut stroke_buf);
        if n_strokes > 0 {
            // Ellipses expand to a 12-point octagon-ish ring on the stack.
            let mut ring: [Pt; 13] = [(0.0, 0.0); 13];
            for stroke in &stroke_buf[..n_strokes] {
                let pts: &[Pt] = match stroke {
                    StrokeDef::Line(p) => p,
                    StrokeDef::Oval(cx, cy, rx, ry) => {
                        const K: [(f32, f32); 12] = [
                            (1.0, 0.44), (0.71, 0.93), (0.44, 1.0), (-0.44, 1.0),
                            (-0.71, 0.93), (-1.0, 0.44), (-1.0, -0.44), (-0.71, -0.93),
                            (-0.44, -1.0), (0.44, -1.0), (0.71, -0.93), (1.0, -0.44),
                        ];
                        for (i, (kx, ky)) in K.iter().enumerate() {
                            ring[i] = (cx + rx * kx, cy + ry * ky);
                        }
                        ring[12] = ring[0];
                        &ring[..]
                    }
                };
                for pair in pts.windows(2) {
                    let (x0, y0) = pair[0];
                    let (x1, y1) = pair[1];
                    batch.line(
                        pen + x0 * scale,
                        y - y0 * scale,
                        pen + x1 * scale,
                        y - y1 * scale,
                        lw,
                        color,
                    );
                }
                // Round caps and joints so polylines read as one stroke.
                for &(gx, gy) in pts.iter() {
                    batch.circle(pen + gx * scale, y - gy * scale, lw * 0.5, color);
                }
            }
        }
        pen += advance(size);
    }
    w
}


/// Per-character presentation style. Only translation and *uniform* scale
/// are representable here on purpose: glyphs must keep their shape (the
/// squash feeling is carried by the display panel, glow, sparks, sound
/// and vibration, never by non-uniform glyph scaling).
#[derive(Clone, Copy)]
pub struct CharStyle {
    pub dx: f32,
    pub dy: f32,
    pub scale: f32,
    pub color: Color,
}

impl CharStyle {
    pub fn plain(color: Color) -> Self {
        CharStyle { dx: 0.0, dy: 0.0, scale: 1.0, color }
    }
}

/// Draw text where each character can be offset / uniformly scaled /
/// recoloured by `style(index, char)`. The advance grid never moves, so
/// neighbouring characters keep their places while one flies in.
pub fn draw_text_styled<F: FnMut(usize, char) -> CharStyle>(
    batch: &mut Batch,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    align: Align,
    mut style: F,
) -> f32 {
    let w = text_width(text, size);
    let mut pen = match align {
        Align::Left => x,
        Align::Center => x - w / 2.0,
        Align::Right => x - w,
    };
    for (i, ch) in text.chars().enumerate() {
        let st = style(i, ch);
        let csize = size * st.scale.max(0.01);
        // Keep the glyph centred on its normal cell while it scales.
        let cx = pen + advance(size) / 2.0 + st.dx;
        let baseline = y + st.dy + (csize - size) / 2.0;
        let one = [ch; 1];
        let buf: String = one.iter().collect();
        draw_text(batch, &buf, cx, baseline, csize, st.color, Align::Center);
        pen += advance(size);
    }
    w
}
