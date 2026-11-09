//! The frame's inner edge, as one loop: where the black (the island, the
//! bar's drops, the frame beyond the screen) meets the picture. Light that
//! runs along the frame follows this loop, so it rounds the island and the
//! drops instead of passing under them.
//!
//! The loop starts at the middle of the island's lower edge and runs with
//! the picture on its right: out along the island's bottom, up its right
//! side onto the top edge, round the right drop (down its side, along its
//! bottom, onto the right edge), down, along the bottom, up the left edge,
//! round the left drop, back along the top and down the island's left side.
//! Each vertex has a radius; corners are circular arcs, convex (the light
//! outside them: the island's, the drops' free corners) or concave (inside:
//! fillets and the screen's own corners).
//!
//! The light itself is emitted, not painted: its pixels carry more colour
//! than alpha (premultiplied), so composited over the picture they mostly
//! add to it, the way light does, and only a little occludes (`OCCLUSION`).
//! Its cross-section (`glow`) is a white-hot line at the edge, the colour's
//! glow round it and a wide soft bloom. Straight stretches are a column of
//! that cross-section turned towards the picture, convex corners a ring of
//! it, concave corners a square in which each pixel takes its exact
//! distance from the two edges and the arc between them; the strength along
//! the loop is the mask they are composited through.

use std::cell::RefCell;

use cairo::Context;

use crate::island::Rect;

pub type Rgb = (f64, f64, f64);

/// How far light reaches into the picture (its bloom's end).
pub const DEPTH: f64 = 36.0;
/// Spacing of the strength samples along a straight stretch.
const STEP: f64 = 8.0;
/// How much of what lies under the light it hides (0: pure addition).
const OCCLUSION: f64 = 0.45;

#[derive(Clone, Copy, Debug)]
enum Piece {
    /// from (x, y) along the unit (dx, dy) for `len`; the picture lies along
    /// the normal (-dy, dx)
    Line { x: f64, y: f64, dx: f64, dy: f64, len: f64 },
    /// a convex corner round (cx, cy) by `r`, from the picture's side of the
    /// edge coming in (`u`, a unit vector) to that of the edge going out
    /// (`v`): the light lies outside the circle, in the quarter they span
    Ring { cx: f64, cy: f64, r: f64, u: (f64, f64), v: (f64, f64) },
    /// a concave corner at the vertex (x, y): the edges leave it along `u`
    /// (back along the one coming in) and `v`, rounded by `r`; the
    /// rectangle they span (`a` along `u`, `b` along `v`) is lit as one
    /// piece, the straight stretches stopping at its sides
    Square { x: f64, y: f64, r: f64, a: f64, b: f64, u: (f64, f64), v: (f64, f64) },
}

impl Piece {
    /// How much of the loop it takes.
    fn len(&self) -> f64 {
        match *self {
            Piece::Line { len, .. } => len,
            Piece::Ring { r, .. } => r * std::f64::consts::FRAC_PI_2,
            Piece::Square { r, a, b, .. } => (a - r) + (b - r) + r * std::f64::consts::FRAC_PI_2,
        }
    }
}

/// The island's box (as last drawn) and its corner radius, its fillets.
#[derive(Clone, Copy, Debug)]
pub struct Island {
    pub rect: Rect,
    pub radius: f64,
    pub fillet: f64,
}

/// A bar drop in a top corner: how far it stands out and how tall it is.
#[derive(Clone, Copy, Debug)]
pub struct Drop {
    pub w: f64,
    pub h: f64,
}

pub struct Outline {
    pieces: Vec<(Piece, f64)>,
    /// the loop's length
    pub len: f64,
    /// where the right screen edge begins going down (a notification's
    /// light reaches about this far, and a little further)
    pub right_edge: f64,
}

/// Drops' free corners and fillets.
const DROP_RADIUS: f64 = crate::menu_style::tight(14.0);
const DROP_FILLET: f64 = crate::menu_style::tight(14.0);

impl Outline {
    /// The loop on a screen `w`×`h` with corners `corner`, the island (or
    /// a point `cx` on the top edge when it is up in the edge) and the
    /// drops (left, right).
    pub fn new(w: f64, h: f64, corner: f64, island: Option<Island>, cx: f64, drops: [Option<Drop>; 2]) -> Outline {
        let mut v: Vec<(f64, f64, f64)> = Vec::new();
        let island = island.filter(|i| i.rect.w > 1.0 && i.rect.h > 1.0);
        match island {
            Some(i) => {
                let (x0, x1, y1) = (i.rect.x, i.rect.x + i.rect.w, i.rect.y + i.rect.h);
                v.push((x0 + i.rect.w / 2.0, y1, 0.0));
                v.push((x1, y1, i.radius));
                v.push((x1, 0.0, i.fillet));
            }
            None => v.push((cx, 0.0, 0.0)),
        }
        match drops[1] {
            Some(d) => {
                v.push((w - d.w, 0.0, DROP_FILLET));
                v.push((w - d.w, d.h, DROP_RADIUS));
                v.push((w, d.h, DROP_FILLET));
            }
            None => v.push((w, 0.0, corner)),
        }
        let right_edge_vertex = v.len() - 1;
        v.push((w, h, corner));
        v.push((0.0, h, corner));
        match drops[0] {
            Some(d) => {
                v.push((0.0, d.h, DROP_FILLET));
                v.push((d.w, d.h, DROP_RADIUS));
                v.push((d.w, 0.0, DROP_FILLET));
            }
            None => v.push((0.0, 0.0, corner)),
        }
        if let Some(i) = island {
            let (x0, y1) = (i.rect.x, i.rect.y + i.rect.h);
            v.push((x0, 0.0, i.fillet));
            v.push((x0, y1, i.radius));
        }
        let n = v.len();
        let at = |i: usize| v[i % n];
        let unit = |a: (f64, f64, f64), b: (f64, f64, f64)| {
            let len = (b.0 - a.0).hypot(b.1 - a.1);
            if len < 1e-9 { (0.0, 0.0, 0.0) } else { ((b.0 - a.0) / len, (b.1 - a.1) / len, len) }
        };
        // each vertex's corner: its radius (as far as its neighbours leave
        // it room) and which way it turns
        let shape: Vec<(f64, i8)> = (0..n).map(|i| {
            let (p, c, q) = (at(i + n - 1), at(i), at(i + 1));
            let (dx, dy, l0) = unit(p, c);
            let (ox, oy, l1) = unit(c, q);
            let r = c.2.min(l0 / 2.0).min(l1 / 2.0).max(0.0);
            // the picture is on the right of travel, along (-dy, dx): turning
            // towards it is concave
            let towards = ox * -dy + oy * dx;
            (r, if towards > 0.5 { 1 } else if towards < -0.5 { -1 } else { 0 })
        }).collect();
        // how far along the edges coming in and going out each corner's
        // piece takes: a convex one its arc; a concave one lights a whole
        // rectangle, out to the light's reach or to where the corner at the
        // edge's other end begins (half way, when that one is concave too)
        let reach = |len: f64, (r, kind): (f64, i8), other: (f64, i8)| -> f64 {
            match kind {
                1 => r.max(DEPTH.min(match other.1 { 1 => len / 2.0, -1 => len - other.0, _ => len })),
                -1 => r,
                _ => 0.0,
            }
        };
        struct Turn { r: f64, kind: i8, cut_in: f64, cut_out: f64 }
        let turns: Vec<Turn> = (0..n).map(|i| {
            let (l0, l1) = (unit(at(i + n - 1), at(i)).2, unit(at(i), at(i + 1)).2);
            let here = shape[i];
            Turn {
                r: here.0,
                kind: here.1,
                cut_in: reach(l0, here, shape[(i + n - 1) % n]),
                cut_out: reach(l1, here, shape[(i + 1) % n]),
            }
        }).collect();
        let mut pieces = Vec::new();
        let mut s = 0.0;
        let mut right_edge = 0.0;
        for i in 0..n {
            let (c, q) = (at(i), at(i + 1));
            let (dx, dy, len) = unit(c, q);
            if len < 1e-9 {
                continue;
            }
            // the straight stretch between this corner's piece and the next
            let j = (i + 1) % n;
            let (c0, c1) = (turns[i].cut_out, turns[j].cut_in);
            let line = Piece::Line { x: c.0 + dx * c0, y: c.1 + dy * c0, dx, dy, len: (len - c0 - c1).max(0.0) };
            if i == right_edge_vertex {
                right_edge = s;
            }
            s += push(&mut pieces, line, s);
            // then the next vertex's corner
            let (ox, oy, _) = unit(q, at(j + 1));
            let t = &turns[j];
            let corner = match t.kind {
                // the picture's side of each edge: (-dy, dx)
                -1 => Piece::Ring {
                    cx: q.0 - dx * t.r + dy * t.r,
                    cy: q.1 - dy * t.r - dx * t.r,
                    r: t.r,
                    u: (-dy, dx),
                    v: (-oy, ox),
                },
                1 => Piece::Square { x: q.0, y: q.1, r: t.r, a: t.cut_in, b: t.cut_out, u: (-dx, -dy), v: (ox, oy) },
                _ => continue,
            };
            s += push(&mut pieces, corner, s);
        }
        Outline { pieces, len: s, right_edge }
    }

    /// Light the loop in `colour`, its strength at `s` along it (at the
    /// point (x, y)) given by `strength(s, x, y)`. Returns the rectangles
    /// it lit.
    pub fn paint(&self, cr: &Context, colour: Rgb, strength: &dyn Fn(f64, f64, f64) -> f64) -> Vec<Rect> {
        let glow = Glow::new(colour);
        let mut lit = Vec::new();
        for &(piece, s0) in &self.pieces {
            let rect = match piece {
                Piece::Line { x, y, dx, dy, len } => paint_line(cr, &glow, x, y, dx, dy, len, s0, strength),
                Piece::Ring { cx, cy, r, u, v } => paint_ring(cr, &glow, cx, cy, r, u, v, s0, strength),
                Piece::Square { x, y, r, a, b, u, v } => paint_square(cr, &glow, x, y, r, (a, b), u, v, s0, strength),
            };
            lit.extend(rect);
        }
        lit
    }
}

fn push(pieces: &mut Vec<(Piece, f64)>, piece: Piece, s: f64) -> f64 {
    let len = piece.len();
    if len > 1e-6 || matches!(piece, Piece::Square { .. }) {
        pieces.push((piece, s));
    }
    len
}

/// The light's cross-section `d` px into the picture from the edge: how
/// much of the colour, and how much white (the hot line at the edge).
fn profile(d: f64) -> (f64, f64) {
    if !(0.0..DEPTH).contains(&d) {
        return (0.0, 0.0);
    }
    let t = d / DEPTH;
    let taper = (1.0 - t * t).powi(2);
    let core = (-(d / 1.1).powi(2)).exp();
    let line = (-d / 3.4).exp();
    let bloom = (-(d / 15.0).powi(2)).exp() * taper;
    (0.75 * line + 0.5 * bloom, 0.45 * core)
}

/// The light `d` px into the picture in `colour`: premultiplied (r, g, b,
/// a), the colour brighter than the alpha.
pub fn glow(colour: Rgb, d: f64) -> [f64; 4] {
    let (col, white) = profile(d);
    // the hot line is white with a breath of the colour
    let ch = |c: f64| (c * col + (0.6 + 0.4 * c) * white).min(1.0);
    [ch(colour.0), ch(colour.1), ch(colour.2), (OCCLUSION * (col + white)).min(1.0)]
}

/// One ARGB32 pixel (native-endian, premultiplied) of `glow`, scaled by
/// `k`.
fn pixel(g: [f64; 4], k: f64) -> u32 {
    let b = |v: f64| (255.0 * (v * k).clamp(0.0, 1.0)).round() as u32;
    (b(g[3]) << 24) | (b(g[0]) << 16) | (b(g[1]) << 8) | b(g[2])
}

/// A table of `glow` over the light's depth, `n` entries per px.
pub fn glow_table(colour: Rgb, per_px: f64) -> Vec<u32> {
    let n = (DEPTH * per_px).ceil() as usize + 1;
    (0..n).map(|i| pixel(glow(colour, i as f64 / per_px), 1.0)).collect()
}

/// Rows of the cross-section column (over `DEPTH`), and the corner
/// pictures' pixels per logical px.
const COLUMN_N: usize = 144;
const CORNER_RES: f64 = 3.0;
/// The corners' table: entries per px.
const TABLE_RES: f64 = 16.0;

/// The light in one colour, ready to paint: its cross-section as a column
/// (straight stretches), and its corners as they are needed.
struct Glow {
    colour: Rgb,
    column: cairo::SurfacePattern,
    table: Vec<u32>,
}

impl Glow {
    fn new(colour: Rgb) -> Glow {
        let mut image = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, COLUMN_N as i32).expect("glow column");
        let stride = image.stride() as usize;
        {
            let mut data = image.data().expect("glow column data");
            for row in 0..COLUMN_N {
                let d = (row as f64 + 0.5) * DEPTH / COLUMN_N as f64;
                data[row * stride..row * stride + 4].copy_from_slice(&pixel(glow(colour, d), 1.0).to_ne_bytes());
            }
        }
        let column = cairo::SurfacePattern::create(&image);
        column.set_extend(cairo::Extend::Pad);
        // denser than the screen's pixels: nearest is as smooth, and much cheaper
        column.set_filter(cairo::Filter::Fast);
        Glow { colour, column, table: glow_table(colour, TABLE_RES) }
    }

    fn at(&self, d: f64) -> u32 {
        if d < 0.0 {
            return 0;
        }
        self.table.get((d * TABLE_RES).round() as usize).copied().unwrap_or(0)
    }

    /// A corner's picture (kept for the next frames): `convex` a ring of
    /// radius `r`, else a concave rectangle `a`×`b` rounded by `r`. Pixels
    /// at `CORNER_RES` per px, the corner's origin at (0, 0).
    fn corner(&self, convex: bool, r: f64, (a, b): (f64, f64)) -> cairo::SurfacePattern {
        let q = |v: f64| (v * 64.0).round() as i64;
        let key = (q(self.colour.0), q(self.colour.1), q(self.colour.2), convex, q(r), q(a), q(b));
        if let Some(p) = CORNERS.with(|c| c.borrow().iter().find(|e| e.0 == key).map(|e| e.1.clone())) {
            return p;
        }
        let (sw, sh) = if convex { (r + DEPTH, r + DEPTH) } else { (a, b) };
        let (pw, ph) = ((sw * CORNER_RES).ceil().max(1.0) as usize, (sh * CORNER_RES).ceil().max(1.0) as usize);
        let mut image = cairo::ImageSurface::create(cairo::Format::ARgb32, pw as i32, ph as i32).expect("glow corner");
        let stride = image.stride() as usize;
        {
            let mut data = image.data().expect("glow corner data");
            for j in 0..ph {
                let y = (j as f64 + 0.5) / CORNER_RES;
                for i in 0..pw {
                    let x = (i as f64 + 0.5) / CORNER_RES;
                    let d = if convex {
                        x.hypot(y) - r
                    } else if x < r && y < r {
                        // inside the arc: from it towards its centre
                        r - (r - x).hypot(r - y)
                    } else {
                        x.min(y)
                    };
                    data[j * stride + i * 4..j * stride + i * 4 + 4].copy_from_slice(&self.at(d).to_ne_bytes());
                }
            }
        }
        let pattern = cairo::SurfacePattern::create(&image);
        // finer than the screen's pixels (up to 3×): nearest is as smooth
        pattern.set_filter(cairo::Filter::Fast);
        // (clipped to its own square: padding keeps its sides from fading)
        pattern.set_extend(cairo::Extend::Pad);
        CORNERS.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() >= CORNER_CACHE {
                c.remove(0);
            }
            c.push((key, pattern.clone()));
        });
        pattern
    }
}

type CornerKey = (i64, i64, i64, bool, i64, i64, i64);
const CORNER_CACHE: usize = 64;

thread_local! {
    /// Corner pictures recently used (the island at rest reuses them every
    /// frame).
    static CORNERS: RefCell<Vec<(CornerKey, cairo::SurfacePattern)>> = const { RefCell::new(Vec::new()) };
}

/// A corner picture's pattern placed with its origin at `o` and its axes
/// along `u` and `v`.
fn place(pattern: &cairo::SurfacePattern, o: (f64, f64), u: (f64, f64), v: (f64, f64)) {
    let k = CORNER_RES;
    pattern.set_matrix(cairo::Matrix::new(
        k * u.0, k * v.0, k * u.1, k * v.1,
        -k * (o.0 * u.0 + o.1 * u.1), -k * (o.0 * v.0 + o.1 * v.1),
    ));
}

/// The axis-aligned rectangle spanned from `o` by `a` along `u` and `b`
/// along `v`.
fn span(o: (f64, f64), u: (f64, f64), v: (f64, f64), a: f64, b: f64) -> Rect {
    let xs = [o.0, o.0 + u.0 * a, o.0 + v.0 * b, o.0 + u.0 * a + v.0 * b];
    let ys = [o.1, o.1 + u.1 * a, o.1 + v.1 * b, o.1 + u.1 * a + v.1 * b];
    let (x0, x1) = (xs.iter().copied().fold(f64::INFINITY, f64::min), xs.iter().copied().fold(f64::NEG_INFINITY, f64::max));
    let (y0, y1) = (ys.iter().copied().fold(f64::INFINITY, f64::min), ys.iter().copied().fold(f64::NEG_INFINITY, f64::max));
    Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
}

/// A straight stretch: the cross-section turned towards the picture,
/// through a gradient along it for the strength; only its lit part.
#[allow(clippy::too_many_arguments)]
fn paint_line(cr: &Context, glow: &Glow, x: f64, y: f64, dx: f64, dy: f64, len: f64, s0: f64, strength: &dyn Fn(f64, f64, f64) -> f64) -> Option<Rect> {
    if len < 0.5 {
        return None;
    }
    let n = (len / STEP).ceil().max(1.0) as usize;
    let samples: Vec<(f64, f64)> = (0..=n).map(|i| {
        let t = (i as f64 * len / n as f64).min(len);
        (t, strength(s0 + t, x + dx * t, y + dy * t))
    }).collect();
    let first = samples.iter().position(|s| s.1 > 0.003)?;
    let last = samples.iter().rposition(|s| s.1 > 0.003).unwrap_or(first);
    let (lo, hi) = (first.saturating_sub(1), (last + 1).min(n));
    let (t0, t1) = (samples[lo].0, samples[hi].0.max(samples[lo].0 + 0.5));
    let gradient = cairo::LinearGradient::new(x + dx * t0, y + dy * t0, x + dx * t1, y + dy * t1);
    for (t, a) in &samples[lo..=hi] {
        gradient.add_color_stop_rgba(((t - t0) / (t1 - t0)).clamp(0.0, 1.0), 0.0, 0.0, 0.0, a.clamp(0.0, 1.0));
    }
    // the column runs along the normal (-dy, dx), into the picture
    let (nx, ny) = (-dy, dx);
    let k = COLUMN_N as f64 / DEPTH;
    glow.column.set_matrix(cairo::Matrix::new(dx, k * nx, dy, k * ny, -(dx * x + dy * y), -k * (nx * x + ny * y)));
    let band = span((x + dx * t0, y + dy * t0), (dx, dy), (nx, ny), t1 - t0, DEPTH);
    cr.save().unwrap();
    cr.rectangle(band.x, band.y, band.w, band.h);
    cr.clip();
    let _ = cr.set_source(&glow.column);
    let _ = cr.mask(&gradient);
    cr.restore().unwrap();
    Some(band)
}

/// A convex corner: a ring of light outside the arc, its strength following
/// the loop round it (a gradient across the corner, from the edge coming in
/// to the edge going out: far cheaper than a mesh, and the strength barely
/// changes over a corner).
#[allow(clippy::too_many_arguments)]
fn paint_ring(cr: &Context, glow: &Glow, cx: f64, cy: f64, r: f64, u: (f64, f64), v: (f64, f64), s0: f64, strength: &dyn Fn(f64, f64, f64) -> f64) -> Option<Rect> {
    let len = r * std::f64::consts::FRAC_PI_2;
    let reach = r + DEPTH;
    // a point at `radius` and angle `a` (0 along `u`, a right angle along `v`)
    let point = |radius: f64, a: f64| (cx + radius * (a.cos() * u.0 + a.sin() * v.0), cy + radius * (a.cos() * u.1 + a.sin() * v.1));
    let along: Vec<(f64, f64)> = (0..=RING_STOPS).map(|j| {
        let a = std::f64::consts::FRAC_PI_2 * j as f64 / RING_STOPS as f64;
        let (x, y) = point(r, a);
        // where that angle falls across the chord from `u` to `v`
        ((1.0 - a.cos() + a.sin()) / 2.0, strength(s0 + len * j as f64 / RING_STOPS as f64, x, y).clamp(0.0, 1.0))
    }).collect();
    if along.iter().all(|a| a.1 <= 0.003) {
        return None;
    }
    // across the corner at the light's brightest radii
    let mid = r + 0.25 * DEPTH;
    let (p0, p1) = (point(mid, 0.0), point(mid, std::f64::consts::FRAC_PI_2));
    let gradient = cairo::LinearGradient::new(p0.0, p0.1, p1.0, p1.1);
    for (t, a) in along {
        gradient.add_color_stop_rgba(t, 0.0, 0.0, 0.0, a);
    }
    let picture = glow.corner(true, r, (0.0, 0.0));
    place(&picture, (cx, cy), u, v);
    let quarter = span((cx, cy), u, v, reach, reach);
    cr.save().unwrap();
    cr.rectangle(quarter.x, quarter.y, quarter.w, quarter.h);
    cr.clip();
    let _ = cr.set_source(&picture);
    let _ = cr.mask(&gradient);
    cr.restore().unwrap();
    Some(quarter)
}

/// Strength stops round a ring.
const RING_STOPS: usize = 4;

/// A concave corner: the rectangle the two edges span from the vertex
/// (`a` along `u`, `b` along `v`), each pixel lit by its distance from the
/// edges and the arc; the strength along the loop spread across it (a
/// gradient from one side to the other through the arc's middle).
#[allow(clippy::too_many_arguments)]
fn paint_square(cr: &Context, glow: &Glow, x: f64, y: f64, r: f64, (a, b): (f64, f64), u: (f64, f64), v: (f64, f64), s0: f64, strength: &dyn Fn(f64, f64, f64) -> f64) -> Option<Rect> {
    if a < 0.5 || b < 0.5 {
        return None;
    }
    let arc = r * std::f64::consts::FRAC_PI_2;
    let at = |i: f64, j: f64| (x + i * u.0 + j * v.0, y + i * u.1 + j * v.1);
    let (ax, ay) = at(a, 0.0);
    let (bx, by) = at(0.0, b);
    // the arc's middle
    let m = r * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
    let (mx, my) = at(m, m);
    let len = (a - r) + arc + (b - r);
    let mid = (a - r) + arc / 2.0;
    let (sa, sm, sb) = (strength(s0, ax, ay), strength(s0 + mid, mx, my), strength(s0 + len, bx, by));
    if sa.max(sm).max(sb) <= 0.003 {
        return None;
    }
    // (the arc's middle projects on to the line from A to B at a / (a + b))
    let gradient = cairo::LinearGradient::new(ax, ay, bx, by);
    for (t, s) in [(0.0, sa), (a / (a + b), sm), (1.0, sb)] {
        gradient.add_color_stop_rgba(t, 0.0, 0.0, 0.0, s.clamp(0.0, 1.0));
    }
    let picture = glow.corner(false, r, (a, b));
    place(&picture, (x, y), u, v);
    let rect = span((x, y), u, v, a, b);
    cr.save().unwrap();
    cr.rectangle(rect.x, rect.y, rect.w, rect.h);
    cr.clip();
    let _ = cr.set_source(&picture);
    let _ = cr.mask(&gradient);
    cr.restore().unwrap();
    Some(rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loop lit by `strength`, over a dark grey: each pixel's green
    /// above the grey.
    fn lit(outline: &Outline, strength: &dyn Fn(f64) -> f64) -> impl Fn(usize, usize) -> u8 + use<> {
        let mut surface = cairo::ImageSurface::create(cairo::Format::Rgb24, 600, 400).unwrap();
        {
            let cr = Context::new(&surface).unwrap();
            cr.set_source_rgb(0.1, 0.1, 0.1);
            cr.paint().unwrap();
            outline.paint(&cr, (0.2, 0.6, 1.0), &|s, _, _| strength(s));
        }
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap().to_vec();
        move |x, y| data[y * stride + x * 4 + 1].saturating_sub(26)
    }

    fn screen() -> Outline {
        Outline::new(600.0, 400.0, 16.0,
            Some(Island { rect: Rect { x: 250.0, y: 0.0, w: 100.0, h: 32.0 }, radius: 14.0, fillet: 14.0 }),
            300.0, [Some(Drop { w: 120.0, h: 32.0 }), Some(Drop { w: 150.0, h: 32.0 })])
    }

    #[test]
    fn the_loop_rounds_the_island_and_both_drops() {
        let o = screen();
        // roughly: the island's half, the top, round the drops, the screen
        assert!(o.len > 1900.0 && o.len < 2.0 * (600.0 + 400.0) + 600.0, "{}", o.len);
        let all = lit(&o, &|_| 1.0);
        assert!(all(300, 33) > 60, "under the island");
        assert!(all(352, 10) > 60, "beside the island");
        assert!(all(400, 1) > 60, "the top edge between them");
        assert!(all(448, 10) > 60, "beside the right drop");
        assert!(all(520, 34) > 60, "under the right drop");
        assert!(all(598, 200) > 60, "the right edge");
        assert!(all(60, 34) > 60, "under the left drop");
        assert_eq!(all(300, 200), 0, "the middle of the picture");
    }

    #[test]
    fn a_wave_from_the_island_reaches_the_drop_before_the_edge_below_it() {
        let o = screen();
        // light out to 220 px along the loop, both ways from the island
        let near = lit(&o, &|s| if s.min(o.len - s) < 220.0 { 1.0 } else { 0.0 });
        assert!(near(448, 10) > 60, "down the right drop's side");
        assert_eq!(near(598, 200), 0, "not yet down the right edge");
        assert!(o.right_edge > 250.0 && o.right_edge < 500.0, "{}", o.right_edge);
    }

    #[test]
    fn the_light_is_emitted_not_painted() {
        // over white it stays white (it adds), over black it shows its colour
        let g = glow((1.0, 0.2, 0.2), 2.0);
        assert!(g[0] > g[3], "more colour than alpha: {g:?}");
        let over = |dst: f64, c: f64| c + dst * (1.0 - g[3]);
        assert!(over(1.0, g[0]) >= 1.0 && over(1.0, g[1]) > 0.6);
        // a hot, whitish line at the very edge, the colour further in
        let edge = glow((1.0, 0.2, 0.2), 0.0);
        let inside = glow((1.0, 0.2, 0.2), 8.0);
        assert!(edge[1] / edge[0] > inside[1] / inside[0]);
        assert_eq!(glow((1.0, 1.0, 1.0), DEPTH), [0.0; 4]);
    }

    #[test]
    fn a_concave_corner_is_one_smooth_piece() {
        // the screen's top-left corner, lit evenly: along the diagonal the
        // light falls off as from one edge, without a seam where the
        // straight stretches begin
        let o = Outline::new(600.0, 400.0, 8.0, None, 300.0, [None, None]);
        let all = lit(&o, &|_| 1.0);
        // (further from the corner than from the other edge, it is that
        // edge's light: it never rises again, nor jumps)
        for line in [(8..60).map(|x| all(x, 20)).collect::<Vec<u8>>(), (8..60).map(|y| all(20, y)).collect()] {
            for pair in line.windows(2) {
                assert!(pair[1] <= pair[0] + 1 && pair[0] - pair[1].min(pair[0]) <= 10, "a seam: {line:?}");
            }
        }
    }
}

#[cfg(test)]
mod gallery {
    use super::*;

    /// The whole loop lit evenly round the island and a drop, close up:
    /// target/gallery/outline-lit.png (the light's shape round each turn).
    #[test]
    #[ignore = "writes target/gallery/outline-lit.png"]
    fn outline_lit() {
        let zoom = 3.0;
        let (cw, ch) = (460.0, 90.0);
        let out = cairo::ImageSurface::create(cairo::Format::Rgb24, (cw * zoom) as i32, (ch * zoom) as i32).unwrap();
        let cr = Context::new(&out).unwrap();
        cr.scale(zoom, zoom);
        cr.translate(-240.0, 0.0);
        cr.set_source_rgb(0.10, 0.17, 0.22);
        cr.paint().unwrap();
        let island = Island { rect: Rect { x: 300.0, y: 0.0, w: 200.0, h: 32.0 }, radius: 7.0, fillet: 7.0 };
        let o = Outline::new(900.0, 600.0, 8.0, Some(island), 400.0, [None, Some(Drop { w: 220.0, h: 32.0 })]);
        o.paint(&cr, (0.165, 0.67, 0.93), &|_, _, _| 1.0);
        cr.set_source_rgb(0.0, 0.0, 0.0);
        crate::drop::notch(&cr, 300.0, 500.0, 0.0, 32.0, 7.0, 7.0, 0.0);
        let _ = cr.fill();
        crate::drop::corner(&cr, 900.0, true, 220.0, 32.0, 7.0, 7.0, 0.0);
        let _ = cr.fill();
        drop(cr);
        std::fs::create_dir_all("target/gallery").unwrap();
        out.write_to_png(&mut std::fs::File::create("target/gallery/outline-lit.png").unwrap()).unwrap();
    }
}
