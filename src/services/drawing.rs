//! Technical drawings of one machine, computed from its database row
//! (design §6.11, §8.4). Pure geometry: millimetres in, SVG coordinates out.
//!
//! Drawing units: **1 unit = 10 мм** (1 cm), ground at y = 0, y grows
//! downwards (the SVG convention), the machine faces +x.
//!
//! * **Side view** – the body of the machine's class (a fixed drawing per
//!   class, `templates/partials/drawing/body_*.html`) is scaled so that its
//!   height equals the machine's real height. A trench is dug at the real
//!   digging depth and a dash-dot arm reaches its bottom. The arm pose is
//!   found with two-link inverse kinematics (the law of cosines), the parked
//!   arm uses fixed angles. A 1,80 м person stands next to the machine.
//! * **Front view** – the machine between two gate posts. The gate is the
//!   narrowest opening in whole 10 cm that the machine passes with at least
//!   1 cm on each side.
//!
//! The SVG `viewBox` is the scene in units, so the browser scales the whole
//! scene to the page width. Texts and arrowheads are multiplied by `inv`
//! (scene units per „sheet“ unit) so they keep the same size on every
//! machine, small or large: the sheet is always 1 080 wide (side view) or
//! 320 wide (front view), exactly like the mockups.

use crate::format;
use crate::models::{Illustration, Machine};

type Pt = (f64, f64);

/// Width of the side-view sheet; the mockup's drawing has the same width.
const SIDE_SHEET_W: f64 = 1080.0;
/// Room for the giant numeral („3,80 м“) right of its leader line, in sheet units.
const NUMERAL_W: f64 = 296.0;
/// Where the 1,80 м person stands.
const PERSON_X: f64 = 84.0;
/// Absolute angles of the parked arm (boom, stick, bucket), as in the mockup.
const PARKED: Angles = Angles { boom: -34.0, stick: 66.0, bucket: 140.0 };
/// Bucket angle when digging: the teeth point down into the trench.
const DIG_BUCKET_DEG: f64 = 77.75;
/// The arm reaches into the trench at 89 % of its length (never fully stretched).
const REACH_SHARE: f64 = 0.89;

/// Front view: the sheet is 320 × at most 430 units.
const FRONT_SHEET_HALF_W: f64 = 160.0;
const FRONT_SHEET_MAX_H: f64 = 430.0;

/// One decimal is plenty for an SVG coordinate: 12.345 → „12.3“, 4.0 → „4“.
fn n(x: f64) -> String {
    let r = (x * 10.0).round() / 10.0;
    if r == 0.0 {
        "0".to_string()
    } else if r.fract() == 0.0 {
        format!("{}", r as i64)
    } else {
        format!("{r:.1}")
    }
}

fn add(a: Pt, b: Pt) -> Pt {
    (a.0 + b.0, a.1 + b.1)
}

/// Rotates a point around (0, 0) by `deg` degrees (clockwise on screen).
fn rot(p: Pt, deg: f64) -> Pt {
    let (s, c) = deg.to_radians().sin_cos();
    (p.0 * c - p.1 * s, p.0 * s + p.1 * c)
}

/// Multiplies every x of an SVG path by `kx` and every y by `ky`.
/// The arm templates only use absolute `M`, `L`, `Q` and `Z` with x/y pairs.
pub fn scale_path(d: &str, kx: f64, ky: f64) -> String {
    let mut out = Vec::new();
    let mut next_is_x = true;
    for token in d.split_whitespace() {
        let (command, number) = match token.chars().next() {
            Some(c) if c.is_ascii_alphabetic() => token.split_at(1),
            _ => ("", token),
        };
        if !command.is_empty() {
            next_is_x = true;
        }
        let scaled = match number.parse::<f64>() {
            Ok(v) => {
                let k = if next_is_x { kx } else { ky };
                next_is_x = !next_is_x;
                n(v * k)
            }
            Err(_) => String::new(),
        };
        out.push(format!("{command}{scaled}"));
    }
    out.join(" ")
}

// ── The excavator arm ──

/// Arm parts drawn for the midi class (boom 300, stick 180, bucket 1,0), each
/// with its pin at (0, 0) and pointing along +x. Other arms are these shapes
/// stretched: long parts get longer much faster than they get thicker.
const BOOM: &str = "M-16 -6 L-8 -22 L132 -54 Q156 -60 176 -50 L310 -12 L314 8 L300 16 L176 -16 L156 -20 L12 18 L-12 14 Z";
const BOOM_LINE: &str = "M20 8 L150 -26 L296 6";
const STICK: &str = "M-50 -24 L-28 -34 L168 -14 L186 -5 L186 7 L168 13 L6 15 L-20 11 L-48 -6 Z";
const BUCKET: &str = "M-8 8 L-9 -16 L6 -28 L30 -50 Q56 -66 76 -40 L82 -18 L93 -5 L82 3 L14 12 Z";
const BUCKET_LINE: &str = "M80 -18 L72 2 M-2 -6 L22 -36";

/// Thickness factor of a part that is `k` times longer than the template.
fn thick(k: f64) -> f64 {
    if k >= 1.0 { k.sqrt() } else { k.powf(0.75) }
}

/// Absolute angles in degrees (0 = pointing right, positive = clockwise on screen).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Angles {
    pub boom: f64,
    pub stick: f64,
    pub bucket: f64,
}

/// One arm placed in the drawing.
#[derive(Debug, Clone)]
struct Arm {
    /// Boom foot pin and the foot of the boom cylinder.
    pivot: Pt,
    cyl_base: Pt,
    /// Boom and stick length (pin to pin).
    l1: f64,
    l2: f64,
    /// Length factors of boom, stick and bucket against the templates, and
    /// the matching thickness factors.
    kb: f64,
    ks: f64,
    kk: f64,
    tb: f64,
    ts: f64,
    /// Outer width of the hydraulic cylinders.
    cyl_w: f64,
}

/// Where the parts of an arm are for given angles.
#[derive(Debug, Clone, Copy)]
struct Pose {
    /// Boom tip (= stick pin), stick tip (= bucket pin), bucket teeth.
    boom_tip: Pt,
    stick_tip: Pt,
    tooth: Pt,
    /// Cylinder anchors: boom lug, stick cylinder on boom / on stick lever,
    /// bucket cylinder on stick / on bucket ear.
    lug: Pt,
    stick_a: Pt,
    stick_b: Pt,
    bucket_a: Pt,
    bucket_b: Pt,
}

impl Arm {
    fn new(pivot: Pt, cyl_base: Pt, l1: f64, l2: f64, bucket: f64, cyl_w: f64) -> Arm {
        let kb = l1 / 300.0;
        let ks = l2 / 180.0;
        Arm { pivot, cyl_base, l1, l2, kb, ks, kk: bucket, tb: thick(kb), ts: thick(ks), cyl_w }
    }

    /// Teeth relative to the bucket pin, before rotation.
    fn tooth_offset(&self) -> Pt {
        (92.0 * self.kk, -4.0 * self.kk)
    }

    fn pose(&self, a: Angles) -> Pose {
        let boom_tip = add(self.pivot, rot((self.l1, 0.0), a.boom));
        let stick_tip = add(boom_tip, rot((self.l2, 0.0), a.stick));
        Pose {
            boom_tip,
            stick_tip,
            tooth: add(stick_tip, rot(self.tooth_offset(), a.bucket)),
            lug: add(self.pivot, rot((128.0 * self.kb, -8.0 * self.tb), a.boom)),
            stick_a: add(self.pivot, rot((150.0 * self.kb, -46.0 * self.tb), a.boom)),
            stick_b: add(boom_tip, rot((-38.0 * self.ks, -16.0 * self.ts), a.stick)),
            bucket_a: add(boom_tip, rot((24.0 * self.ks, -22.0 * self.ts), a.stick)),
            bucket_b: add(stick_tip, rot((6.0 * self.kk, -26.0 * self.kk), a.bucket)),
        }
    }

    /// Inverse kinematics: the boom and stick angles that put the bucket pin
    /// on `wrist` with the elbow up (as an excavator digs). The triangle
    /// pivot – elbow – wrist has sides l1, l2 and d, so the law of cosines
    /// gives the angle between the boom and the line pivot→wrist.
    fn reach(&self, wrist: Pt, bucket: f64) -> Angles {
        let (dx, dy) = (wrist.0 - self.pivot.0, wrist.1 - self.pivot.1);
        let d = dx.hypot(dy).max(1.0);
        let cos_alpha = ((self.l1 * self.l1 + d * d - self.l2 * self.l2) / (2.0 * self.l1 * d)).clamp(-1.0, 1.0);
        let boom = dy.atan2(dx).to_degrees() - cos_alpha.acos().to_degrees();
        let elbow = add(self.pivot, rot((self.l1, 0.0), boom));
        let stick = (wrist.1 - elbow.1).atan2(wrist.0 - elbow.0).to_degrees();
        Angles { boom, stick, bucket }
    }

    /// The same arm with boom and stick `f` times longer (for a machine whose
    /// digging depth is beyond what its class drawing can reach).
    fn stretched(&self, f: f64) -> Arm {
        Arm::new(self.pivot, self.cyl_base, self.l1 * f, self.l2 * f, self.kk, self.cyl_w)
    }
}

// ── View structs read by partials/drawing_side.html and drawing_front.html ──

#[derive(Debug, Clone, PartialEq)]
pub struct Circle {
    pub cx: String,
    pub cy: String,
    pub r: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rect {
    pub x: String,
    pub y: String,
    pub w: String,
    pub h: String,
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { x: n(x), y: n(y), w: n(w), h: n(h) }
}

fn circle(cx: f64, cy: f64, r: f64) -> Circle {
    Circle { cx: n(cx), cy: n(cy), r: n(r) }
}

/// One arm part: `<g transform><path d/><path detail/>pins</g>`.
#[derive(Debug, Clone)]
pub struct PartView {
    /// `boom`, `stick` or `bucket` (`data-part`).
    pub name: &'static str,
    pub transform: String,
    pub d: String,
    /// Thin detail line (empty for the phantom and the stick).
    pub detail: String,
    pub pins: Vec<Circle>,
}

/// A hydraulic cylinder between two anchors: the rod spans the whole
/// distance, the barrel keeps its fixed length.
#[derive(Debug, Clone)]
pub struct CylView {
    pub name: &'static str,
    pub x1: String,
    pub y1: String,
    pub x2: String,
    pub y2: String,
    /// End of the barrel.
    pub bx: String,
    pub by: String,
    pub rod_w: String,
    pub barrel_w: String,
    pub inner_w: String,
    pub pin_r: String,
}

#[derive(Debug, Clone)]
pub struct ArmView {
    pub boom: PartView,
    pub stick: PartView,
    pub bucket: PartView,
    pub cyl_boom: CylView,
    pub cyl_stick: CylView,
    pub cyl_bucket: CylView,
}

/// A dimension: extension lines, the dimension line with arrows, the text.
#[derive(Debug, Clone)]
pub struct Dim {
    pub ext: String,
    pub line: String,
    pub text: String,
    /// `translate(x y) [rotate(-90)] scale(inv)`: the text keeps its size.
    pub text_transform: String,
    /// White box under the text, when the text sits on top of other lines.
    pub bg: Option<Rect>,
}

fn transform_text(x: f64, y: f64, rotate: bool, inv: f64) -> String {
    let rotation = if rotate { " rotate(-90)" } else { "" };
    format!("translate({} {}){rotation} scale({})", n(x), n(y), inv_text(inv))
}

/// The counter-scale needs more precision than a coordinate.
fn inv_text(inv: f64) -> String {
    format!("{inv:.3}")
}

fn tr(at: Pt, deg: f64) -> String {
    format!("translate({} {}) rotate({})", n(at.0), n(at.1), n(deg))
}

fn pins(list: &[(f64, f64, f64)], kx: f64, ky: f64) -> Vec<Circle> {
    list.iter().map(|&(x, y, r)| circle(x * kx, y * ky, r * ky.min(1.6))).collect()
}

fn cylinder(name: &'static str, a: Pt, b: Pt, barrel: f64, w: f64) -> CylView {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy).max(1.0);
    let barrel = barrel.min(len - 6.0);
    CylView {
        name,
        x1: n(a.0),
        y1: n(a.1),
        x2: n(b.0),
        y2: n(b.1),
        bx: n(a.0 + dx / len * barrel),
        by: n(a.1 + dy / len * barrel),
        rod_w: n((w * 0.36).max(2.5)),
        barrel_w: n(w),
        inner_w: n((w - 4.0).max(1.5)),
        pin_r: n(w * 0.34),
    }
}

/// The parked arm with its three cylinders (port of `arm()` in gen.js).
fn arm_view(arm: &Arm, a: Angles) -> ArmView {
    let p = arm.pose(a);
    let cw = arm.cyl_w * arm.tb;
    ArmView {
        boom: PartView {
            name: "boom",
            transform: tr(arm.pivot, a.boom),
            d: scale_path(BOOM, arm.kb, arm.tb),
            detail: scale_path(BOOM_LINE, arm.kb, arm.tb),
            pins: pins(&[(0.0, 0.0, 6.0), (300.0, 0.0, 6.0), (150.0, -46.0, 4.5), (128.0, -8.0, 4.5)], arm.kb, arm.tb),
        },
        stick: PartView {
            name: "stick",
            transform: tr(p.boom_tip, a.stick),
            d: scale_path(STICK, arm.ks, arm.ts),
            detail: String::new(),
            pins: pins(&[(0.0, 0.0, 5.5), (180.0, 0.0, 5.0), (-38.0, -16.0, 4.5), (24.0, -22.0, 4.0)], arm.ks, arm.ts),
        },
        bucket: PartView {
            name: "bucket",
            transform: tr(p.stick_tip, a.bucket),
            d: scale_path(BUCKET, arm.kk, arm.kk),
            detail: scale_path(BUCKET_LINE, arm.kk, arm.kk),
            pins: pins(&[(0.0, 0.0, 4.5), (6.0, -26.0, 3.5)], arm.kk, arm.kk),
        },
        cyl_boom: cylinder("cyl-boom", arm.cyl_base, p.lug, 78.0 * arm.kb, cw),
        cyl_stick: cylinder("cyl-stick", p.stick_a, p.stick_b, 112.0 * arm.ks, cw * 0.95),
        cyl_bucket: cylinder("cyl-bucket", p.bucket_a, p.bucket_b, 124.0 * arm.ks, cw * 0.85),
    }
}

/// The dash-dot arm at maximum depth: outlines only, two pins on the boom, one on the stick.
fn phantom_view(arm: &Arm, a: Angles) -> Vec<PartView> {
    let p = arm.pose(a);
    vec![
        PartView {
            name: "boom",
            transform: tr(arm.pivot, a.boom),
            d: scale_path(BOOM, arm.kb, arm.tb),
            detail: String::new(),
            pins: vec![circle(0.0, 0.0, 5.0), circle(arm.l1, 0.0, 5.0)],
        },
        PartView {
            name: "stick",
            transform: tr(p.boom_tip, a.stick),
            d: scale_path(STICK, arm.ks, arm.ts),
            detail: String::new(),
            pins: vec![circle(arm.l2, 0.0, 4.5)],
        },
        PartView {
            name: "bucket",
            transform: tr(p.stick_tip, a.bucket),
            d: scale_path(BUCKET, arm.kk, arm.kk),
            detail: String::new(),
            pins: vec![],
        },
    ]
}

// ── Class drawings ──────────────────────────────────────────────────────────

/// What the side view needs to know about a class drawing (numbers from
/// the drawing script gen.js, in units of that drawing).
struct ClassShape {
    /// Left and right end of the body and its highest point (negative).
    x0: f64,
    x1: f64,
    top: f64,
    /// x of the highest point (the cab roof), where the height is measured.
    top_x: f64,
    /// Boom foot pin, boom cylinder foot, boom and stick length, bucket size, cylinder width.
    pivot: Pt,
    cyl_base: Pt,
    l1: f64,
    l2: f64,
    bucket: f64,
    cyl_w: f64,
    /// The backhoe loader digs behind itself: its body is drawn mirrored so
    /// the trench is on the right like for every other machine, and its own
    /// folded arm is part of the body (we draw only the phantom).
    mirrored: bool,
}

fn class_shape(class: Illustration) -> ClassShape {
    match class {
        Illustration::Mini => ClassShape {
            x0: 23.0, x1: 216.0, top: -231.6, top_x: 61.3,
            pivot: (158.0, -66.0), cyl_base: (164.0, -46.0), l1: 196.0, l2: 112.0, bucket: 0.58, cyl_w: 10.0,
            mirrored: false,
        },
        Illustration::Midi => ClassShape {
            x0: 153.0, x1: 450.0, top: -255.0, top_x: 236.0,
            pivot: (360.0, -95.0), cyl_base: (372.0, -60.0), l1: 300.0, l2: 180.0, bucket: 1.0, cyl_w: 11.0,
            mirrored: false,
        },
        Illustration::Crawler => ClassShape {
            x0: 27.0, x1: 524.6, top: -312.0, top_x: 331.4,
            pivot: (490.0, -168.0), cyl_base: (512.0, -112.0), l1: 570.0, l2: 290.0, bucket: 1.65, cyl_w: 10.0,
            mirrored: false,
        },
        Illustration::Wheeled => ClassShape {
            x0: 31.0, x1: 500.0, top: -325.7, top_x: 295.6,
            pivot: (452.0, -184.0), cyl_base: (470.0, -132.0), l1: 520.0, l2: 260.0, bucket: 1.45, cyl_w: 10.0,
            mirrored: false,
        },
        Illustration::Backhoe => ClassShape {
            x0: -26.1, x1: 698.0, top: -434.6, top_x: -1.7,
            pivot: (78.0, -160.0), cyl_base: (90.0, -100.0), l1: 236.0, l2: 186.0, bucket: 0.82, cyl_w: 10.0,
            mirrored: true,
        },
    }
}

// ── Side view ───────────────────────────────────────────────────────────────

/// Everything `partials/drawing_side.html` draws.
#[derive(Debug, Clone)]
pub struct SideView {
    pub class: Illustration,
    pub view_box: String,
    /// Scene units per sheet unit (texts are multiplied by it).
    pub inv: String,
    /// Arrowhead size (12 sheet units).
    pub marker: String,
    pub soil_x: String,
    pub soil_w: String,
    pub gravel_h: String,
    pub stones: Vec<Circle>,
    pub pit: Rect,
    pub ground: String,
    pub person_transform: String,
    pub body_transform: String,
    /// `None` for the backhoe loader (its folded arm is in the body drawing).
    pub arm: Option<ArmView>,
    pub phantom: Vec<PartView>,
    pub person_dim: Dim,
    pub height_dim: Dim,
    /// Maximum depth: extension and dimension line, leader to the numeral.
    pub depth_ext: String,
    pub depth_line: String,
    pub leader: String,
    pub leader_dot: Circle,
    pub numeral_transform: String,
    /// „3,80“ (the unit „м“ is a separate, smaller tspan).
    pub numeral: String,
    pub numeral_label_transform: String,
    pub title: String,
    pub desc: String,
}

/// Stones in the gravel band (positions from the mockup, repeated every 1 080 units).
const STONES: [(f64, f64, f64); 12] = [
    (40.0, 250.0, 4.0), (96.0, 300.0, 3.0), (150.0, 262.0, 5.0), (210.0, 330.0, 3.0),
    (262.0, 284.0, 4.0), (330.0, 318.0, 3.0), (388.0, 262.0, 4.0), (800.0, 300.0, 4.0),
    (862.0, 262.0, 3.0), (930.0, 330.0, 5.0), (990.0, 280.0, 3.0), (1030.0, 250.0, 4.0),
];

/// „3,80“: millimetres as metres with two decimals, without the unit.
fn meters_number(mm: i64) -> String {
    let cm = (mm + 5).div_euclid(10);
    format!("{},{:02}", cm / 100, cm % 100)
}

pub fn side_view(m: &Machine) -> SideView {
    let shape = class_shape(m.illustration);
    let height = m.height_mm.max(500) as f64 / 10.0;
    let depth = m.dig_depth_mm.max(300) as f64 / 10.0;
    // The class drawing is scaled so its highest point is the real height.
    let k = height / -shape.top;

    // First pass with the mockup's sheet scale; the final scale is known only
    // once the scene width is (the body moves a little to the right when texts grow).
    let mut inv = 1.0;
    let mut view = side_view_with(m, &shape, k, depth, inv);
    for _ in 0..3 {
        let next = view.1 / SIDE_SHEET_W;
        if (next - inv).abs() < 0.001 {
            break;
        }
        inv = next;
        view = side_view_with(m, &shape, k, depth, inv);
    }
    view.0
}

/// Builds the side view for a given text scale `inv`; also returns the scene width.
fn side_view_with(m: &Machine, shape: &ClassShape, k: f64, depth: f64, inv: f64) -> (SideView, f64) {
    let height = -shape.top * k;
    // The height dimension (and its label) sits between the person and the
    // body; bigger labels push the body to the right.
    let body_x = 113.0 + 40.0 * inv;
    let dim_x = body_x - 20.0 * inv + 5.0; // its label box ends 5 units into the body, as in the mockup
    // body coordinates → scene
    let place = |p: Pt| -> Pt {
        if shape.mirrored { (body_x + k * (shape.x1 - p.0), k * p.1) } else { (body_x + k * (p.0 - shape.x0), k * p.1) }
    };
    let body_transform = if shape.mirrored {
        format!("translate({} 0) scale({:.4} {:.4})", n(body_x + k * shape.x1), -k, k)
    } else {
        format!("translate({} 0) scale({:.4})", n(body_x - k * shape.x0), k)
    };
    let body_front = body_x + k * (shape.x1 - shape.x0);

    // The arm of this machine, at the machine's scale.
    let base_arm = Arm::new(place(shape.pivot), place(shape.cyl_base), shape.l1 * k, shape.l2 * k, shape.bucket * k, shape.cyl_w);

    // Where the teeth go: at the bottom of the trench, in front of the body.
    let tooth_rel = rot(base_arm.tooth_offset(), DIG_BUCKET_DEG);
    let wrist_y = depth - tooth_rel.1;
    let dy = wrist_y - base_arm.pivot.1;
    let wrist_x_min = body_front + 60.0 - tooth_rel.0;
    let preferred = REACH_SHARE * (base_arm.l1 + base_arm.l2);
    let dx = (preferred * preferred - dy * dy).max(0.0).sqrt();
    let wrist = ((base_arm.pivot.0 + dx).max(wrist_x_min), wrist_y);
    // A depth beyond the class drawing's reach: lengthen boom and stick.
    let needed = (wrist.0 - base_arm.pivot.0).hypot(dy);
    let longest = 0.97 * (base_arm.l1 + base_arm.l2);
    let arm = if needed > longest { base_arm.stretched(needed / longest) } else { base_arm };
    let dig = arm.reach(wrist, DIG_BUCKET_DEG);
    let tooth = arm.pose(dig).tooth;

    // Parked arm (not for the backhoe loader) and how far it reaches.
    let (arm_view_opt, arm_right, arm_top) = if shape.mirrored {
        (None, body_front, -height)
    } else {
        let p = arm.pose(PARKED);
        let points = [p.boom_tip, p.stick_tip, p.tooth, p.lug, p.stick_a, p.stick_b, p.bucket_a, p.bucket_b];
        let right = points.iter().map(|q| q.0).fold(f64::MIN, f64::max) + 25.0 * arm.kk;
        let top = points.iter().map(|q| q.1).fold(f64::MAX, f64::min) - 25.0 * arm.tb;
        (Some(arm_view(&arm, PARKED)), right, top)
    };

    // Trench from the front of the machine to well past the bucket.
    let pit_x0 = body_front - 2.0;
    let pit_x1 = (tooth.0 + 166.0).max(pit_x0 + 200.0);
    let pit_bottom = depth + 10.0;
    let soil_bottom = (depth + 50.0).max(260.0);

    // The numeral stands right of the trench and never over the parked arm.
    let num_x = (pit_x1 + 54.0).max(arm_right + 40.0);
    let width = num_x + NUMERAL_W * inv;
    let top = (-360.0 * inv).min(arm_top - 30.0).min(-height - 40.0);
    let view_h = soil_bottom - top;

    let stones = (0..)
        .map(|i| i as f64 * SIDE_SHEET_W)
        .take_while(|offset| *offset < width)
        .flat_map(|offset| STONES.iter().map(move |&(x, y, r)| (x + offset, y, r)))
        .filter(|&(x, y, _)| x < width - 6.0 && y < soil_bottom - 6.0 && (x < pit_x0 - 8.0 || x > pit_x1 + 8.0))
        .map(|(x, y, r)| circle(x, y, r))
        .collect();

    let dim_line_x = num_x - 14.0;
    let leader_top = -226.0 * inv;
    let roof = place((shape.top_x, shape.top));
    let label_cy = -height / 2.0 + 9.0;

    let view = SideView {
        class: m.illustration,
        view_box: format!("0 {} {} {}", n(top), n(width), n(view_h)),
        inv: inv_text(inv),
        marker: n(12.0 * inv),
        soil_x: "0".to_string(),
        soil_w: n(width),
        gravel_h: n(soil_bottom - 220.0),
        stones,
        pit: rect(pit_x0, -1.0, pit_x1 - pit_x0, pit_bottom + 1.0),
        ground: format!("M0 0 H{} V{} H{} V0 H{}", n(pit_x0), n(pit_bottom), n(pit_x1), n(width)),
        person_transform: format!("translate({} 0)", n(PERSON_X)),
        body_transform,
        arm: arm_view_opt,
        phantom: phantom_view(&arm, dig),
        person_dim: Dim {
            ext: "M58 -180 H34 M58 0 H34".to_string(),
            line: "M42 -178 V-2".to_string(),
            text: "1,80\u{a0}м".to_string(),
            text_transform: transform_text(24.0, -90.0, true, inv),
            bg: None,
        },
        height_dim: Dim {
            ext: format!("M{} {} H{} M{} 0 H{}", n(roof.0), n(-height), n(dim_x - 10.0), n(body_x - 3.0), n(dim_x - 10.0)),
            line: format!("M{} {} V-2", n(dim_x), n(-height + 2.0)),
            text: format::number(m.height_mm),
            text_transform: transform_text(dim_x, label_cy, true, inv),
            bg: Some(rect(dim_x - 20.0 * inv, label_cy - 54.0 * inv, 40.0 * inv, 108.0 * inv)),
        },
        depth_ext: format!("M{} {} H{}", n(tooth.0 + 10.0), n(tooth.1), n(num_x - 2.0)),
        depth_line: format!("M{} 2 V{}", n(dim_line_x), n(tooth.1 - 2.0)),
        leader: format!("M{} -2 V{}", n(dim_line_x), n(leader_top)),
        leader_dot: circle(dim_line_x, leader_top, 4.0 * inv),
        numeral_transform: transform_text(num_x, -220.0 * inv, false, inv),
        numeral: meters_number(m.dig_depth_mm),
        numeral_label_transform: transform_text(num_x + 6.0 * inv, -180.0 * inv, false, inv),
        title: format!("{}, страничен изглед с размери", m.name),
        desc: format!(
            "Височина {}. Максимална дълбочина на копаене {}, показана с пунктирано рамо в изкопа. \
             До машината стои човек с ръст 1,80\u{a0}м.",
            format::millimeters(m.height_mm),
            format::millimeters(m.dig_depth_mm)
        ),
    };
    (view, width)
}

// ── Front view at the gate ──────────────────────────────────────────────────

/// The narrowest gate the machine passes: whole 10 cm, at least 1 cm free on
/// each side. 1 960 мм → 2 000 мм, 750 мм → 800 мм.
pub fn gate_mm(width_mm: i64) -> i64 {
    (width_mm + 20 + 99) / 100 * 100
}

/// Everything `partials/drawing_front.html` draws.
#[derive(Debug, Clone)]
pub struct FrontView {
    pub view_box: String,
    pub marker: String,
    pub soil: Rect,
    pub clay: Rect,
    pub ground: String,
    pub posts: Vec<Rect>,
    pub caps: Vec<Rect>,
    /// `scale(kx ky)` of the midi front drawing (196 wide, 255 high) to the
    /// machine's real width and height; its strokes do not scale.
    pub machine_transform: String,
    /// Dozer blade in front (mini, midi; the wheeled excavator's stabiliser blade).
    pub blade: bool,
    /// Tyres instead of tracks.
    pub wheels: bool,
    /// Backhoe loader: the loader bucket in front instead of the boom.
    pub loader: bool,
    pub gate_dim: Dim,
    pub width_dim: Dim,
    pub title: String,
    pub desc: String,
}

pub fn front_view(m: &Machine) -> FrontView {
    let w = m.width_mm.max(300) as f64 / 10.0;
    let h = m.height_mm.max(500) as f64 / 10.0;
    let gate = gate_mm(m.width_mm) as f64 / 10.0;
    let half = (gate / 2.0 + 60.0).max(w / 2.0 + 40.0);
    let tallest = h.max(178.0);
    let top = -(tallest + 95.0);
    // A narrow machine gets its width written under the dimension line.
    let narrow = w < 150.0;
    let bottom = if narrow { 112.0 } else { 80.0 };
    let s = (FRONT_SHEET_HALF_W / half).min(FRONT_SHEET_MAX_H / (bottom - top));
    let inv = 1.0 / s;
    let half_visible = FRONT_SHEET_HALF_W * inv;
    let gate_dim_y = -(tallest + 41.0);
    let width_text_y = if narrow { 54.0 + 30.0 * inv } else { 54.0 };
    let clearance = (gate_mm(m.width_mm) - m.width_mm) / 2;

    FrontView {
        view_box: format!("{} {} {} {}", n(-half_visible), n(top), n(2.0 * half_visible), n(bottom - top)),
        marker: n(12.0 * inv),
        soil: rect(-half_visible, 0.0, 2.0 * half_visible, 30.0),
        clay: rect(-half_visible, 30.0, 2.0 * half_visible, bottom - 30.0),
        ground: format!("M{} 0 H{}", n(-half_visible), n(half_visible)),
        posts: vec![rect(-gate / 2.0 - 26.0, -170.0, 26.0, 170.0), rect(gate / 2.0, -170.0, 26.0, 170.0)],
        caps: vec![rect(-gate / 2.0 - 30.0, -178.0, 34.0, 8.0), rect(gate / 2.0 - 4.0, -178.0, 34.0, 8.0)],
        machine_transform: format!("scale({:.4} {:.4})", w / 196.0, h / 255.0),
        blade: matches!(m.illustration, Illustration::Mini | Illustration::Midi | Illustration::Wheeled),
        wheels: matches!(m.illustration, Illustration::Wheeled | Illustration::Backhoe),
        loader: m.illustration == Illustration::Backhoe,
        gate_dim: Dim {
            ext: format!(
                "M{a} -182 V{y} M{b} -182 V{y}",
                a = n(-gate / 2.0),
                b = n(gate / 2.0),
                // a narrow gate: the text is wider than the gate, so the lines stop under it
                y = n(gate_dim_y - if gate < 150.0 * inv { 4.0 } else { 10.0 })
            ),
            line: format!("M{} {} H{}", n(-gate / 2.0 + 2.0), n(gate_dim_y), n(gate / 2.0 - 2.0)),
            text: format!("порта {}", format::meters(gate_mm(m.width_mm))),
            text_transform: transform_text(0.0, gate_dim_y - 10.0, false, inv),
            bg: None,
        },
        width_dim: Dim {
            ext: format!("M{a} 4 V64 M{b} 4 V64", a = n(-w / 2.0), b = n(w / 2.0)),
            line: format!("M{} 54 H{}", n(-w / 2.0 + 2.0), n(w / 2.0 - 2.0)),
            text: format::meters(m.width_mm),
            text_transform: transform_text(0.0, width_text_y, false, inv),
            bg: Some(rect(-58.0 * inv, width_text_y - 20.0 * inv, 116.0 * inv, 40.0 * inv)),
        },
        title: format!("Изглед отпред: {} между стълбовете на порта", m.name),
        desc: format!(
            "Машината е широка {}. Отворът на портата е {}, остават по {} от всяка страна.",
            format::millimeters(m.width_mm),
            format::millimeters(gate_mm(m.width_mm)),
            format::millimeters(clearance)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn midi_arm() -> Arm {
        Arm::new((360.0, -95.0), (372.0, -60.0), 300.0, 180.0, 1.0, 11.0)
    }

    #[test]
    fn paths_scale_x_and_y_separately() {
        assert_eq!(scale_path("M-16 -6 L10 20 Q1 2 3 4 Z", 2.0, 0.5), "M-32 -3 L20 10 Q2 1 6 2 Z");
        assert_eq!(scale_path(BOOM, 1.0, 1.0), BOOM);
    }

    #[test]
    fn inverse_kinematics_reproduces_the_mockup_pose() {
        // The mockup's digging pose (boom 44°, stick 100°) puts the stick tip here:
        let arm = midi_arm();
        let a = arm.reach((544.5, 290.7), DIG_BUCKET_DEG);
        assert!((a.boom - 44.0).abs() < 0.2, "boom {}", a.boom);
        assert!((a.stick - 100.0).abs() < 0.2, "stick {}", a.stick);
        let p = arm.pose(a);
        assert!((p.stick_tip.0 - 544.5).abs() < 0.5 && (p.stick_tip.1 - 290.7).abs() < 0.5);
    }

    #[test]
    fn gate_is_the_next_whole_ten_centimetres() {
        assert_eq!(gate_mm(1_960), 2_000);
        assert_eq!(gate_mm(750), 800);
        assert_eq!(gate_mm(980), 1_000);
        assert_eq!(gate_mm(990), 1_100);
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!(n(12.345), "12.3");
        assert_eq!(n(4.0), "4");
        assert_eq!(n(-0.01), "0");
        assert_eq!(meters_number(3_800), "3,80");
        assert_eq!(meters_number(1_720), "1,72");
    }
}
