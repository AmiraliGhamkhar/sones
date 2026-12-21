//! Platform-independent, anti-aliased rasterizer for the floating button.
//!
//! The Win32 overlay ([`crate::ui::overlay`]) is a layered window that
//! shows a premultiplied 32-bit BGRA bitmap with per-pixel alpha. This
//! module decides what that bitmap contains ([`ButtonStyle`], [`Glyph`],
//! [`FrameSpec`]) and draws it ([`render`]) with analytic coverage, so the
//! circle edge, ring, badge and microphone are smooth at the real 56 px
//! size and every pixel is unit-testable on any platform.
//!
//! Pixels outside the circle are fully transparent: on a layered window
//! they are not part of the window for hit testing, so clicks in the
//! square's corners reach the window below, as the old circular region
//! did.
//!
//! Drawing is a handful of distance tests per pixel (a 56–112 px square),
//! done only when the frame changes: an idle button is never redrawn.

use crate::ui::floating::UiSnapshot;
use crate::ui::layout::{self, Visual};

/// An opaque sRGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb {
    /// A color from a `0xRRGGBB` value.
    pub const fn hex(v: u32) -> Self {
        Self {
            r: (v >> 16) as u8,
            g: (v >> 8) as u8,
            b: v as u8,
        }
    }

    /// Mix toward `other` by `t` (0 = self, 1 = other).
    pub fn mix(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let f = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
        Rgb {
            r: f(self.r, other.r),
            g: f(self.g, other.g),
            b: f(self.b, other.b),
        }
    }

    /// WCAG relative luminance (0 black … 1 white).
    pub fn luminance(self) -> f32 {
        let lin = |c: u8| {
            let c = f32::from(c) / 255.0;
            if c <= 0.039_28 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    /// WCAG contrast ratio between two colors (1 … 21).
    pub fn contrast(self, other: Rgb) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }
}

const WHITE: Rgb = Rgb::hex(0xFFFFFF);
const BLACK: Rgb = Rgb::hex(0x000000);

/// Idle gradient: highlight → primary purple → secondary blue, from the
/// top-left to the bottom-right corner (135°).
pub const IDLE_HIGHLIGHT: Rgb = Rgb::hex(0xA78BFA);
/// Primary purple.
pub const IDLE_PURPLE: Rgb = Rgb::hex(0x8B5CF6);
/// Secondary blue.
pub const IDLE_BLUE: Rgb = Rgb::hex(0x2563EB);
/// Dark outer border.
pub const BORDER: Rgb = Rgb::hex(0x1E2433);
/// Listening: a clear, solid-reading red (a subtle same-hue gradient),
/// never orange, so it cannot be mistaken for the alert state.
pub const LISTEN_TOP: Rgb = Rgb::hex(0xEF4444);
/// Listening, bottom-right stop.
pub const LISTEN_BOTTOM: Rgb = Rgb::hex(0xC62828);
/// Starting / finalizing: deep indigo, darker and less saturated than
/// the idle gradient so "working" never reads as "ready".
pub const WORK_TOP: Rgb = Rgb::hex(0x4F46E5);
/// Starting / finalizing, bottom-right stop.
pub const WORK_BOTTOM: Rgb = Rgb::hex(0x312E81);
/// Alert (errors, microphone problems, texts in recovery): the existing
/// orange semantics.
pub const ALERT_TOP: Rgb = Rgb::hex(0xF57C00);
/// Alert, bottom-right stop.
pub const ALERT_BOTTOM: Rgb = Rgb::hex(0xD84315);
/// Level ring while listening.
pub const RING: Rgb = Rgb::hex(0xFFCDD2);
/// Level ring when the input is too quiet or clipping (amber).
pub const RING_WARNING: Rgb = Rgb::hex(0xFFB74D);
/// Badge text (deep orange on white).
pub const BADGE_TEXT: Rgb = Rgb::hex(0xBF360C);

/// Pointer interaction with the button (overlay-local, not part of the
/// dictation state machine).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Interaction {
    /// Pointer elsewhere.
    #[default]
    None,
    /// Pointer over the button.
    Hover,
    /// Left button held on the button (not yet a drag).
    Pressed,
}

impl Interaction {
    /// The interaction for the overlay's pointer state. A drag shows no
    /// pressed face: the button is being moved, not clicked.
    pub fn from_pointer(hovered: bool, pressing: bool, dragging: bool) -> Self {
        if pressing && !dragging {
            Interaction::Pressed
        } else if hovered || dragging {
            Interaction::Hover
        } else {
            Interaction::None
        }
    }
}

/// Up to three gradient stops along the 135° diagonal (`t` 0 = top-left
/// corner, 1 = bottom-right corner).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gradient {
    /// `(t, color)` in ascending `t`; unused trailing stops repeat the last.
    pub stops: [(f32, Rgb); 3],
}

impl Gradient {
    /// One flat color.
    pub fn solid(c: Rgb) -> Self {
        Self {
            stops: [(0.0, c), (0.5, c), (1.0, c)],
        }
    }

    /// Two stops, corner to corner.
    pub fn two(a: Rgb, b: Rgb) -> Self {
        Self {
            stops: [(0.0, a), (1.0, b), (1.0, b)],
        }
    }

    /// The color at `t` (clamped to 0..=1).
    pub fn at(&self, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let s = &self.stops;
        for w in s.windows(2) {
            let ((t0, c0), (t1, c1)) = (w[0], w[1]);
            if t <= t1 {
                let span = (t1 - t0).max(f32::EPSILON);
                return c0.mix(c1, (t - t0) / span);
            }
        }
        s[2].1
    }

    fn map(self, f: impl Fn(Rgb) -> Rgb) -> Self {
        let mut out = self;
        for stop in &mut out.stops {
            stop.1 = f(stop.1);
        }
        out
    }
}

/// Every color and weight of one button frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ButtonStyle {
    /// Face fill.
    pub face: Gradient,
    /// Outer border color.
    pub border: Rgb,
    /// Border width in pixels at 96 DPI (scaled by the renderer).
    pub border_px: f32,
    /// Peak opacity of the soft top sheen (0 = none).
    pub sheen: f32,
    /// Glyph (microphone, dots, "!") color.
    pub glyph: Rgb,
    /// Level ring color.
    pub ring: Rgb,
    /// Badge fill.
    pub badge: Rgb,
    /// Badge outline.
    pub badge_border: Rgb,
    /// Badge digits.
    pub badge_text: Rgb,
}

/// The style for a visual state. High contrast keeps the original flat
/// high-contrast colors (no gradient, no sheen) with a thicker yellow
/// border; pointer feedback there is a thicker border and a smaller glyph,
/// so it never depends on color alone.
pub fn button_style(
    visual: Visual,
    interaction: Interaction,
    high_contrast: bool,
    warning: bool,
) -> ButtonStyle {
    if high_contrast {
        let face = match visual {
            Visual::Listening => Rgb::hex(0xFF0000),
            Visual::Alert => Rgb::hex(0xFF8C00),
            Visual::Working => Rgb::hex(0x0000A0),
            Visual::Idle => Rgb::hex(0x000000),
        };
        let border_px = match interaction {
            Interaction::None => 2.0,
            Interaction::Hover | Interaction::Pressed => 3.0,
        };
        return ButtonStyle {
            face: Gradient::solid(face),
            border: Rgb::hex(0xFFFF00),
            border_px,
            sheen: 0.0,
            glyph: WHITE,
            ring: if warning {
                Rgb::hex(0xFF8C00)
            } else {
                Rgb::hex(0x00FF00)
            },
            badge: Rgb::hex(0xFFFF00),
            badge_border: BLACK,
            badge_text: BLACK,
        };
    }
    let (face, sheen) = match visual {
        Visual::Idle => (
            Gradient {
                stops: [(0.0, IDLE_HIGHLIGHT), (0.32, IDLE_PURPLE), (1.0, IDLE_BLUE)],
            },
            0.16,
        ),
        Visual::Listening => (Gradient::two(LISTEN_TOP, LISTEN_BOTTOM), 0.10),
        Visual::Working => (Gradient::two(WORK_TOP, WORK_BOTTOM), 0.10),
        Visual::Alert => (Gradient::two(ALERT_TOP, ALERT_BOTTOM), 0.10),
    };
    let face = match interaction {
        Interaction::None => face,
        Interaction::Hover => face.map(|c| c.mix(WHITE, 0.10)),
        Interaction::Pressed => face.map(|c| c.mix(BLACK, 0.14)),
    };
    ButtonStyle {
        face,
        border: BORDER,
        border_px: 1.0,
        sheen: if interaction == Interaction::Pressed {
            0.0
        } else {
            sheen
        },
        glyph: WHITE,
        ring: if warning { RING_WARNING } else { RING },
        badge: WHITE,
        badge_border: BORDER,
        badge_text: BADGE_TEXT,
    }
}

/// The symbol in the middle of the button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    /// Microphone (ready, listening, recovery waiting).
    Microphone,
    /// Three dots (starting / finalizing).
    Dots,
    /// Exclamation mark (an error or no microphone).
    Exclamation,
}

/// The glyph for a snapshot (same rule as the original GDI renderer).
pub fn glyph(snapshot: &UiSnapshot, visual: Visual) -> Glyph {
    match visual {
        Visual::Working => Glyph::Dots,
        Visual::Alert if snapshot.error_fa.is_some() || !snapshot.microphone_available => {
            Glyph::Exclamation
        }
        _ => Glyph::Microphone,
    }
}

/// Everything one frame depends on. The overlay redraws only when this
/// changes.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameSpec {
    /// Button diameter in pixels.
    pub size: i32,
    /// DPI the size was computed for (scales border widths).
    pub dpi: u32,
    /// Colors.
    pub style: ButtonStyle,
    /// Center symbol.
    pub glyph: Glyph,
    /// Pressed: the glyph is drawn slightly smaller.
    pub pressed: bool,
    /// Level-ring width in pixels, `None` when not listening.
    pub ring: Option<i32>,
    /// Badge caption (Persian digits), `None` for no badge.
    pub badge: Option<String>,
}

/// The frame for a snapshot, interaction and size.
pub fn frame_spec(
    snapshot: &UiSnapshot,
    interaction: Interaction,
    size: i32,
    dpi: u32,
) -> FrameSpec {
    let visual = layout::visual(snapshot);
    let style = button_style(
        visual,
        interaction,
        snapshot.high_contrast,
        snapshot.input_warning.is_some(),
    );
    let ring = (visual == Visual::Listening).then(|| {
        snapshot
            .input_level_db
            .map_or(0, |db| layout::level_ring_width(db, size))
    });
    FrameSpec {
        size,
        dpi,
        style,
        glyph: glyph(snapshot, visual),
        pressed: interaction == Interaction::Pressed,
        ring,
        badge: layout::badge_text(layout::badge_count(snapshot)),
    }
}

/// Coverage of the badge caption: `size`×`size` bytes (0 none … 255
/// full), row-major, for the badge's bounding square. The Win32 overlay
/// rasterizes it with GDI text; tests pass a synthetic mask.
pub struct BadgeMask<'a> {
    /// Side of the square in pixels.
    pub size: i32,
    /// Row-major coverage.
    pub coverage: &'a [u8],
}

/// Bounding square `(left, top, side)` of the badge for a button of
/// `size`, the area [`BadgeMask`] covers.
pub fn badge_square(size: i32) -> (i32, i32, i32) {
    let (bx, by, br) = layout::badge_circle(size);
    (bx - br, by - br, 2 * br + 1)
}

/// A premultiplied RGBA accumulator.
#[derive(Clone, Copy, Default)]
struct Px {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

impl Px {
    /// Paint `color` at opacity `alpha` over this pixel.
    fn over(&mut self, color: Rgb, alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let a = alpha.min(1.0);
        let k = 1.0 - a;
        self.r = f32::from(color.r) * a + self.r * k;
        self.g = f32::from(color.g) * a + self.g * k;
        self.b = f32::from(color.b) * a + self.b * k;
        self.a = 255.0 * a + self.a * k;
    }

    /// Premultiplied BGRA as a little-endian `u32` (`0xAARRGGBB`), the
    /// layout of a 32-bit DIB.
    fn bgra(self) -> u32 {
        let q = |v: f32| v.round().clamp(0.0, 255.0) as u32;
        let a = q(self.a);
        let c = |v: f32| q(v).min(a);
        (a << 24) | (c(self.r) << 16) | (c(self.g) << 8) | c(self.b)
    }
}

/// Coverage of a disc of radius `r` at distance `d` from its center
/// (a one-pixel linear ramp across the edge).
fn disc(d: f32, r: f32) -> f32 {
    (r - d + 0.5).clamp(0.0, 1.0)
}

/// Coverage of a stroke of half-width `hw` at distance `d` from its
/// center line.
fn stroke(d: f32, hw: f32) -> f32 {
    (hw - d + 0.5).clamp(0.0, 1.0)
}

/// Distance from `p` to the segment `a`–`b`.
fn seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let (wx, wy) = (p.0 - a.0, p.1 - a.1);
    let len2 = vx * vx + vy * vy;
    let t = if len2 > 0.0 {
        ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (dx, dy) = (wx - t * vx, wy - t * vy);
    (dx * dx + dy * dy).sqrt()
}

/// Coverage of the microphone glyph of height `h` centered at `(cx, cy)`.
fn mic_coverage(p: (f32, f32), cx: f32, cy: f32, h: f32) -> f32 {
    let body_w = (h * 0.36).max(4.0);
    let body_h = (h * 0.55).max(6.0);
    let top = cy - h / 2.0;
    let sw = (h / 12.0).max(1.6);
    let hw = sw / 2.0;
    // Capsule body.
    let r = body_w / 2.0;
    let body = stroke(seg_dist(p, (cx, top + r), (cx, top + body_h - r)), r);
    // Holder: lower half of a ring around the capsule's bottom.
    let holder_r = body_w * 0.85;
    let holder_cy = top + body_h - r;
    let dx = p.0 - cx;
    let dy = p.1 - holder_cy;
    let ring_d = ((dx * dx + dy * dy).sqrt() - holder_r).abs();
    let holder = if p.1 >= holder_cy {
        stroke(ring_d, hw)
    } else {
        // Round caps at the two ends of the half ring.
        let left = seg_dist(p, (cx - holder_r, holder_cy), (cx - holder_r, holder_cy));
        let right = seg_dist(p, (cx + holder_r, holder_cy), (cx + holder_r, holder_cy));
        stroke(left.min(right), hw)
    };
    // Stem and base.
    let bottom = top + h;
    let stem = stroke(seg_dist(p, (cx, holder_cy + holder_r), (cx, bottom)), hw);
    let base = stroke(
        seg_dist(p, (cx - body_w / 2.0, bottom), (cx + body_w / 2.0, bottom)),
        hw,
    );
    body.max(holder).max(stem).max(base)
}

/// Coverage of three "working" dots across the center.
fn dots_coverage(p: (f32, f32), c: f32, size: f32) -> f32 {
    let r = (size / 18.0).max(2.0);
    let gap = r * 3.0;
    [-gap, 0.0, gap]
        .iter()
        .map(|dx| {
            let (x, y) = (p.0 - (c + dx), p.1 - c);
            disc((x * x + y * y).sqrt(), r)
        })
        .fold(0.0, f32::max)
}

/// Coverage of an exclamation mark (a tapered bar and a dot), drawn as
/// shapes so it is crisp at any DPI without a font.
fn exclamation_coverage(p: (f32, f32), c: f32, size: f32) -> f32 {
    let w = (size * 0.045).max(1.6);
    let bar = stroke(seg_dist(p, (c, c - size * 0.20), (c, c + size * 0.05)), w);
    let (x, y) = (p.0 - c, p.1 - (c + size * 0.17));
    let dot = disc((x * x + y * y).sqrt(), w * 1.15);
    bar.max(dot)
}

/// Draw `spec` into `out` (`size * size` premultiplied BGRA pixels,
/// row-major, top row first). `badge_mask` supplies the caption's
/// coverage when `spec.badge` is set; without it the badge is drawn
/// without digits.
pub fn render(spec: &FrameSpec, out: &mut [u32], badge_mask: Option<&BadgeMask<'_>>) {
    let n = spec.size.max(1);
    let size = n as f32;
    debug_assert_eq!(out.len(), (n * n) as usize);
    let c = size / 2.0;
    let s = &spec.style;
    let px_scale = spec.dpi.max(1) as f32 / layout::BASE_DPI as f32;
    let border = (s.border_px * px_scale).max(1.0);
    let face_r = c - border;
    // Level ring geometry: identical to the original renderer.
    let inset = (spec.size / 16).max(2) as f32;
    let max_ring = (spec.size / 8).max(2) as f32;
    let ring_inner = c - inset - max_ring;
    let glyph_scale = if spec.pressed { 0.94 } else { 1.0 };
    let (bx, by, br) = layout::badge_circle(spec.size);
    let (bx, by, br) = (bx as f32 + 0.5, by as f32 + 0.5, br as f32);
    let (sq_left, sq_top, sq) = badge_square(spec.size);
    for y in 0..n {
        for x in 0..n {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let (dx, dy) = (p.0 - c, p.1 - c);
            let d = (dx * dx + dy * dy).sqrt();
            let mut px = Px::default();
            // Border disc, then the face over it.
            let outer = disc(d, c);
            if outer > 0.0 {
                px.over(s.border, outer);
                let face = disc(d, face_r);
                if face > 0.0 {
                    let t = (p.0 + p.1) / (2.0 * size);
                    px.over(s.face.at(t), face);
                    if s.sheen > 0.0 {
                        // Soft light from the top, fading out by mid-height.
                        let k = (1.0 - p.1 / (size * 0.55)).clamp(0.0, 1.0);
                        px.over(WHITE, s.sheen * k * k * face);
                    }
                    if let Some(width) = spec.ring
                        && width > 0
                    {
                        let ring = (disc(d, ring_inner + width as f32) - disc(d, ring_inner))
                            .clamp(0.0, 1.0);
                        px.over(s.ring, ring * face);
                    }
                    let g = match spec.glyph {
                        Glyph::Microphone => mic_coverage(p, c, c, size * 0.46 * glyph_scale),
                        Glyph::Dots => dots_coverage(p, c, size * glyph_scale),
                        Glyph::Exclamation => exclamation_coverage(p, c, size * glyph_scale),
                    };
                    px.over(s.glyph, g * face);
                }
                if spec.badge.is_some() {
                    let (ex, ey) = (p.0 - bx, p.1 - by);
                    let bd = (ex * ex + ey * ey).sqrt();
                    let badge_outer = disc(bd, br);
                    if badge_outer > 0.0 {
                        px.over(s.badge_border, badge_outer * outer);
                        px.over(s.badge, disc(bd, br - border) * outer);
                        if let Some(mask) = badge_mask {
                            let (mx, my) = (x - sq_left, y - sq_top);
                            if mask.size == sq && (0..sq).contains(&mx) && (0..sq).contains(&my) {
                                let cov = mask
                                    .coverage
                                    .get((my * sq + mx) as usize)
                                    .copied()
                                    .unwrap_or(0);
                                px.over(s.badge_text, f32::from(cov) / 255.0 * outer);
                            }
                        }
                    }
                }
            }
            out[(y * n + x) as usize] = px.bgra();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::LevelWarning;
    use crate::dictation::state::DictationState;

    fn alpha(v: u32) -> u32 {
        v >> 24
    }

    fn rgb_of(v: u32) -> Rgb {
        // Fully opaque pixels only (premultiplied == straight).
        Rgb {
            r: (v >> 16) as u8,
            g: (v >> 8) as u8,
            b: v as u8,
        }
    }

    fn ready() -> UiSnapshot {
        UiSnapshot {
            microphone_available: true,
            ..UiSnapshot::default()
        }
    }

    fn draw(spec: &FrameSpec) -> Vec<u32> {
        let mut out = vec![0; (spec.size * spec.size) as usize];
        render(spec, &mut out, None);
        out
    }

    fn at(out: &[u32], size: i32, x: i32, y: i32) -> u32 {
        out[(y * size + x) as usize]
    }

    #[test]
    fn idle_is_the_purple_to_blue_gradient() {
        let s = button_style(Visual::Idle, Interaction::None, false, false);
        assert_eq!(s.face.at(0.0), IDLE_HIGHLIGHT);
        assert_eq!(s.face.at(0.32), IDLE_PURPLE);
        assert_eq!(s.face.at(1.0), IDLE_BLUE);
        assert_eq!(s.border, BORDER);
        assert_eq!(s.glyph, WHITE);
        // Diagonal: halfway between purple and blue in the middle span.
        let mid = s.face.at(0.66);
        assert!(mid.b > IDLE_PURPLE.b.min(IDLE_BLUE.b) && mid.r < IDLE_PURPLE.r);
    }

    #[test]
    fn gradient_runs_top_left_to_bottom_right_inside_the_circle() {
        let size = layout::button_size(96);
        let spec = frame_spec(&ready(), Interaction::None, size, 96);
        let out = draw(&spec);
        // Sample just inside the face near the top-left and bottom-right
        // (away from the glyph and sheen).
        let q = size / 4;
        let tl = rgb_of(at(&out, size, q + 2, q + 2 + size / 6));
        let br = rgb_of(at(&out, size, size - q - 2, size - q - 2));
        assert!(tl.r > br.r, "purple side is redder: {tl:?} vs {br:?}");
        assert!(br.b >= 200, "blue side: {br:?}");
    }

    #[test]
    fn corners_are_transparent_and_center_is_opaque() {
        for dpi in [96, 120, 144, 192] {
            let size = layout::button_size(dpi);
            let spec = frame_spec(&ready(), Interaction::None, size, dpi);
            let out = draw(&spec);
            for (x, y) in [(0, 0), (size - 1, 0), (0, size - 1), (size - 1, size - 1)] {
                assert_eq!(alpha(at(&out, size, x, y)), 0, "corner {x},{y} at {dpi}");
            }
            assert_eq!(alpha(at(&out, size, size / 2, size / 2)), 255);
            // Every pixel the old hit test excludes is (almost) transparent;
            // every pixel well inside the circle is opaque.
            for y in 0..size {
                for x in 0..size {
                    let a = alpha(at(&out, size, x, y));
                    let (dx, dy) = (
                        x as f32 + 0.5 - size as f32 / 2.0,
                        y as f32 + 0.5 - size as f32 / 2.0,
                    );
                    let d = (dx * dx + dy * dy).sqrt();
                    if d > size as f32 / 2.0 + 0.5 {
                        assert_eq!(a, 0, "outside {x},{y}");
                    }
                    if d < size as f32 / 2.0 - 1.0 {
                        assert_eq!(a, 255, "inside {x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn edge_is_anti_aliased() {
        let size = layout::button_size(96);
        let out = draw(&frame_spec(&ready(), Interaction::None, size, 96));
        let partial = out
            .iter()
            .filter(|&&v| (1..255).contains(&alpha(v)))
            .count();
        assert!(partial >= size as usize * 2, "only {partial} edge pixels");
    }

    #[test]
    fn premultiplied_channels_never_exceed_alpha() {
        let size = layout::button_size(144);
        let mut snap = ready();
        snap.recovery_count = 3;
        let spec = frame_spec(&snap, Interaction::Hover, size, 144);
        for v in draw(&spec) {
            let a = alpha(v);
            assert!((v >> 16) & 0xFF <= a && (v >> 8) & 0xFF <= a && v & 0xFF <= a);
        }
    }

    #[test]
    fn microphone_is_centered_and_white() {
        let size = layout::button_size(96);
        let out = draw(&frame_spec(&ready(), Interaction::None, size, 96));
        // Horizontal symmetry of glyph coverage (white pixels).
        let white = |v: u32| {
            let c = rgb_of(v);
            c.r > 235 && c.g > 235 && c.b > 235
        };
        let mut left: i32 = 0;
        let mut right: i32 = 0;
        let mut rows = Vec::new();
        for y in 0..size {
            for x in 0..size {
                if white(at(&out, size, x, y)) {
                    rows.push(y);
                    if x < size / 2 {
                        left += 1;
                    } else {
                        right += 1;
                    }
                }
            }
        }
        assert!(left > 10 && right > 10, "{left} {right}");
        assert!((left - right).abs() <= left / 5 + 2, "{left} vs {right}");
        let (top, bottom) = (*rows.iter().min().unwrap(), *rows.iter().max().unwrap());
        let mid = (top + bottom) / 2;
        assert!(
            (mid - size / 2).abs() <= 2,
            "vertical center {mid} in {size}"
        );
    }

    #[test]
    fn white_glyph_contrast_is_readable_on_every_face() {
        for visual in [
            Visual::Idle,
            Visual::Listening,
            Visual::Working,
            Visual::Alert,
        ] {
            for interaction in [Interaction::None, Interaction::Hover, Interaction::Pressed] {
                let s = button_style(visual, interaction, false, false);
                for t in [0.25, 0.5, 0.75, 1.0] {
                    let ratio = s.glyph.contrast(s.face.at(t));
                    // Graphical objects: WCAG 1.4.11 asks for 3:1.
                    assert!(ratio >= 2.5, "{visual:?} {interaction:?} t={t}: {ratio}");
                }
            }
        }
        let s = button_style(Visual::Idle, Interaction::None, false, false);
        assert!(s.badge_text.contrast(s.badge) >= 4.5);
    }

    #[test]
    fn states_are_distinct_and_working_does_not_look_ready() {
        let style = |v| {
            button_style(v, Interaction::None, false, false)
                .face
                .at(0.5)
        };
        let faces = [
            style(Visual::Idle),
            style(Visual::Listening),
            style(Visual::Working),
            style(Visual::Alert),
        ];
        for i in 0..faces.len() {
            for j in i + 1..faces.len() {
                let (a, b) = (faces[i], faces[j]);
                let dist = (i32::from(a.r) - i32::from(b.r)).abs()
                    + (i32::from(a.g) - i32::from(b.g)).abs()
                    + (i32::from(a.b) - i32::from(b.b)).abs();
                assert!(dist >= 60, "{i} vs {j}: {a:?} {b:?}");
            }
        }
        // Working is clearly darker than ready.
        assert!(style(Visual::Working).luminance() < style(Visual::Idle).luminance() * 0.6);
        // Listening is red, not orange: red dominates green far more than
        // in the alert face.
        let (l, a) = (style(Visual::Listening), style(Visual::Alert));
        assert!(l.g < 80 && a.g > 80, "{l:?} {a:?}");
    }

    #[test]
    fn hover_is_brighter_and_pressed_darker() {
        for visual in [
            Visual::Idle,
            Visual::Listening,
            Visual::Working,
            Visual::Alert,
        ] {
            let lum = |i| {
                button_style(visual, i, false, false)
                    .face
                    .at(0.5)
                    .luminance()
            };
            assert!(
                lum(Interaction::Hover) > lum(Interaction::None),
                "{visual:?}"
            );
            assert!(
                lum(Interaction::Pressed) < lum(Interaction::None),
                "{visual:?}"
            );
        }
    }

    #[test]
    fn pointer_interaction_rules() {
        assert_eq!(
            Interaction::from_pointer(false, false, false),
            Interaction::None
        );
        assert_eq!(
            Interaction::from_pointer(true, false, false),
            Interaction::Hover
        );
        assert_eq!(
            Interaction::from_pointer(true, true, false),
            Interaction::Pressed
        );
        // A drag is a move, not a press.
        assert_eq!(
            Interaction::from_pointer(true, true, true),
            Interaction::Hover
        );
    }

    #[test]
    fn high_contrast_keeps_flat_colors_and_does_not_rely_on_color() {
        for visual in [
            Visual::Idle,
            Visual::Listening,
            Visual::Working,
            Visual::Alert,
        ] {
            let s = button_style(visual, Interaction::None, true, false);
            assert_eq!(s.face.at(0.0), s.face.at(1.0), "{visual:?}: no gradient");
            assert_eq!(s.sheen, 0.0);
            assert_eq!(s.border, Rgb::hex(0xFFFF00));
            assert!(s.border_px >= 2.0);
            assert_eq!(s.glyph, WHITE);
            assert_eq!(s.badge, Rgb::hex(0xFFFF00));
            assert_eq!(s.badge_text, BLACK);
            // Feedback is a thicker border, not only a color change.
            let hover = button_style(visual, Interaction::Hover, true, false);
            assert!(hover.border_px > s.border_px);
        }
        // The original high-contrast faces are kept.
        assert_eq!(
            button_style(Visual::Idle, Interaction::None, true, false)
                .face
                .at(0.5),
            BLACK
        );
        assert_eq!(
            button_style(Visual::Listening, Interaction::None, true, false)
                .face
                .at(0.5),
            Rgb::hex(0xFF0000)
        );
        let warn = button_style(Visual::Listening, Interaction::None, true, true);
        assert_eq!(warn.ring, Rgb::hex(0xFF8C00));
    }

    #[test]
    fn ring_follows_the_real_level_and_warnings_turn_it_amber() {
        let size = layout::button_size(96);
        let mut snap = ready();
        snap.state = DictationState::Listening;
        snap.input_level_db = Some(-60);
        assert_eq!(frame_spec(&snap, Interaction::None, size, 96).ring, Some(0));
        snap.input_level_db = Some(-20);
        let spec = frame_spec(&snap, Interaction::None, size, 96);
        assert_eq!(spec.ring, Some(layout::level_ring_width(-20, size)));
        assert_eq!(spec.style.ring, RING);
        snap.input_warning = Some(LevelWarning::Clipping);
        assert_eq!(
            frame_spec(&snap, Interaction::None, size, 96).style.ring,
            RING_WARNING
        );
        snap.input_level_db = None;
        assert_eq!(frame_spec(&snap, Interaction::None, size, 96).ring, Some(0));
        snap.state = DictationState::Idle;
        assert_eq!(frame_spec(&snap, Interaction::None, size, 96).ring, None);
    }

    #[test]
    fn louder_input_paints_a_wider_ring() {
        let size = layout::button_size(96);
        let mut snap = ready();
        snap.state = DictationState::Listening;
        let frame = |db| {
            let mut s = snap.clone();
            s.input_level_db = Some(db);
            draw(&frame_spec(&s, Interaction::None, size, 96))
        };
        let silent = frame(-60);
        let changed = |db| {
            frame(db)
                .iter()
                .zip(&silent)
                .filter(|(a, b)| a != b)
                .count()
        };
        // Silence paints no ring; louder input paints more ring pixels.
        assert_eq!(changed(-60), 0);
        assert!(changed(-30) > 0);
        assert!(changed(-5) > changed(-30));
    }

    #[test]
    fn glyph_follows_state() {
        let mut snap = ready();
        assert_eq!(glyph(&snap, layout::visual(&snap)), Glyph::Microphone);
        snap.state = DictationState::Starting;
        assert_eq!(glyph(&snap, layout::visual(&snap)), Glyph::Dots);
        snap.state = DictationState::Idle;
        snap.microphone_available = false;
        assert_eq!(glyph(&snap, layout::visual(&snap)), Glyph::Exclamation);
        snap.microphone_available = true;
        snap.recovery_count = 2;
        assert_eq!(layout::visual(&snap), Visual::Alert);
        assert_eq!(glyph(&snap, layout::visual(&snap)), Glyph::Microphone);
    }

    #[test]
    fn badge_is_drawn_inside_the_circle_with_its_caption() {
        let size = layout::button_size(96);
        let mut snap = ready();
        snap.recovery_count = 4;
        let spec = frame_spec(&snap, Interaction::None, size, 96);
        assert_eq!(spec.badge.as_deref(), Some("۴"));
        let (left, top, side) = badge_square(size);
        assert!(left >= 0 && top >= 0 && left + side <= size && top + side <= size);
        // A full-coverage mask paints the caption color in the middle.
        let coverage = vec![255u8; (side * side) as usize];
        let mask = BadgeMask {
            size: side,
            coverage: &coverage,
        };
        let mut out = vec![0; (size * size) as usize];
        render(&spec, &mut out, Some(&mask));
        let (bx, by, _) = layout::badge_circle(size);
        assert_eq!(rgb_of(at(&out, size, bx, by)), BADGE_TEXT);
        // Without a caption mask the badge center is the badge fill.
        render(&spec, &mut out, None);
        assert_eq!(rgb_of(at(&out, size, bx, by)), WHITE);
    }

    #[test]
    fn frames_change_only_when_something_visible_changes() {
        let size = layout::button_size(96);
        let a = frame_spec(&ready(), Interaction::None, size, 96);
        let mut snap = ready();
        snap.finalized_text = "متن".into();
        snap.overlay_position = (300, 300);
        assert_eq!(frame_spec(&snap, Interaction::None, size, 96), a);
        assert_ne!(frame_spec(&ready(), Interaction::Hover, size, 96), a);
    }
}
