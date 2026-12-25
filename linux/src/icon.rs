//! Draws the drive for the tray, and takes it from one state to the next.
//!
//! The shapes are Filgruvan's own. The Mac app has a symbol of Apple's there,
//! which may only be used on Apple's systems.

use crate::drive::Drive;

/// How long something takes to come or go.
const CHANGE: f32 = 0.35;
/// How long a dot takes to where the next one was.
const STEP: f32 = 0.6;
const DOTS: u8 = 2;

/// One frame. Each part is there to some degree, from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    check: f32,
    cross: f32,
    line: f32,
    up: f32,
    down: f32,
    /// How far the dots are on their way to where the next one is.
    travelled: f32,
}

impl From<Drive> for Look {
    fn from(drive: Drive) -> Self {
        let none = Self { check: 0.0, cross: 0.0, line: 0.0, up: 0.0, down: 0.0, travelled: 0.5 };
        match drive {
            Drive::Offline => none,
            Drive::Synced => Self { check: 1.0, ..none },
            Drive::Problem => Self { cross: 1.0, ..none },
            Drive::Syncing { up, down } => Self { line: 1.0, up: up.into(), down: down.into(), ..none },
        }
    }
}

impl Look {
    fn parts(&self) -> [f32; 5] {
        [self.check, self.cross, self.line, self.up, self.down]
    }

    /// Whether the next frame is another one. Nothing is drawn otherwise.
    pub fn is_moving(&self, goal: &Self) -> bool {
        goal.up + goal.down > 0.0 || self.parts() != goal.parts()
    }

    pub fn step(&mut self, goal: &Self, seconds: f32) {
        let most = seconds / CHANGE;
        let near = |now: f32, goal: f32| now + (goal - now).clamp(-most, most);
        *self = Self {
            check: near(self.check, goal.check),
            cross: near(self.cross, goal.cross),
            line: near(self.line, goal.line),
            up: near(self.up, goal.up),
            down: near(self.down, goal.down),
            travelled: (self.travelled + seconds / STEP).fract(),
        };
    }
}

type Color = [f32; 3];
const GREEN: Color = [0.15, 0.68, 0.38];
const RED: Color = [0.88, 0.11, 0.14];
const WHITE: Color = [1.0; 3];
const LIGHT: Color = [0.95; 3];
const DARK: Color = [0.16; 3];

/// The side of the square that all is drawn in.
const SIDE: f32 = 22.0;

/// How far a point is from a shape. Less than zero is inside.
type Point = (f32, f32);

fn circle(p: Point, middle: Point, radius: f32) -> f32 {
    (p.0 - middle.0).hypot(p.1 - middle.1) - radius
}

fn stroke(p: Point, a: Point, b: Point, width: f32) -> f32 {
    let (along, to) = ((b.0 - a.0, b.1 - a.1), (p.0 - a.0, p.1 - a.1));
    let length = along.0 * along.0 + along.1 * along.1;
    let part = if length > 0.0 { ((to.0 * along.0 + to.1 * along.1) / length).clamp(0.0, 1.0) } else { 0.0 };
    circle(p, (a.0 + along.0 * part, a.1 + along.1 * part), width / 2.0)
}

fn frame(p: Point, middle: Point, half: Point, corner: f32, width: f32) -> f32 {
    let (x, y) = ((p.0 - middle.0).abs() - half.0 + corner, (p.1 - middle.1).abs() - half.1 + corner);
    let edge = x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - corner;
    edge.abs() - width / 2.0
}

fn eased(part: f32) -> f32 {
    part * part * (3.0 - 2.0 * part)
}

/// A picture of `size` pixels each way, as trays want it: alpha, red, green
/// and blue for each. `is_light` is for a dark panel.
pub fn draw(look: &Look, size: u16, is_light: bool) -> Vec<u8> {
    let scale = f32::from(size) / SIDE;
    // How much of a pixel something covers.
    let covers = |distance: f32| (0.5 - distance * scale).clamp(0.0, 1.0);
    let (ink, edge) = if is_light { (LIGHT, DARK) } else { (DARK, LIGHT) };
    let badge = eased((look.check + look.cross).min(1.0));
    let is_bad = if badge > 0.0 { look.cross / (look.check + look.cross) } else { 0.0 };
    let middle = (5.0, 14.0);
    let mut picture = Vec::with_capacity(usize::from(size) * usize::from(size) * 4);
    for y in 0..size {
        for x in 0..size {
            let p = ((f32::from(x) + 0.5) / scale, (f32::from(y) + 0.5) / scale);
            let mut pixel = Pixel::default();
            let (solid, faint) = (drive(p).min(network(p, look)), line(p, look));
            let cut = if badge > 0.0 { 1.0 - covers(circle(p, middle, 5.1 * badge)) } else { 1.0 };
            // Nobody says how dark the panel is, so a thin edge keeps the
            // drive in sight should it be the other way around.
            pixel.paint(edge, 0.4 * covers(solid.min(faint) - 0.9) * cut);
            pixel.paint(ink, covers(solid).max(0.5 * covers(faint)) * cut);
            if badge > 0.0 {
                let mix = |part: usize| GREEN[part] + (RED[part] - GREEN[part]) * is_bad;
                pixel.paint([mix(0), mix(1), mix(2)], covers(circle(p, middle, 4.2 * badge)));
                // The marks shrink with it.
                let q = ((p.0 - middle.0) / badge, (p.1 - middle.1) / badge);
                let check = stroke(q, (-1.9, 0.2), (-0.6, 1.6), 1.3).min(stroke(q, (-0.6, 1.6), (1.9, -1.5), 1.3));
                let cross = stroke(q, (-1.5, -1.5), (1.5, 1.5), 1.3).min(stroke(q, (-1.5, 1.5), (1.5, -1.5), 1.3));
                pixel.paint(WHITE, covers(check * badge) * (1.0 - is_bad));
                pixel.paint(WHITE, covers(cross * badge) * is_bad);
            }
            picture.extend(pixel.bytes());
        }
    }
    picture
}

/// A box with a light and a slot. It is the same in every state.
fn drive(p: Point) -> f32 {
    let shell = frame(p, (11.0, 10.5), (8.25, 4.75), 2.6, 1.5);
    shell.min(circle(p, (16.0, 12.3), 1.1)).min(stroke(p, (6.0, 8.5), (16.0, 8.5), 1.0))
}

const BOTTOM: f32 = 16.0;

fn hub(look: &Look) -> Point {
    (11.0, BOTTOM + 3.3 * eased(look.line))
}

/// What there is on the line. The drive is the one here and the line is the
/// network. So what is sent goes away from the drive, on the left, and what
/// is fetched comes to it, from the right.
fn network(p: Point, look: &Look) -> f32 {
    if look.line <= 0.0 {
        return f32::INFINITY;
    }
    let (hub, grown) = (hub(look), eased(look.line));
    let mut nearest = circle(p, hub, 1.7 * grown).min(stroke(p, (hub.0, BOTTOM - 0.5), hub, 1.4));
    for dot in 0..DOTS {
        // From 0 at the start to 1 at the end.
        let way = (f32::from(dot) + look.travelled) / f32::from(DOTS);
        for (away, side, shown) in [(way, -1.0, look.up), (1.0 - way, 1.0, look.down)] {
            // Little by little at the far end. At the drive, the hub covers it.
            let radius = 1.4 * ((1.0 - away) * 4.0).min(1.0) * grown * shown;
            if radius > 0.0 {
                nearest = nearest.min(circle(p, (hub.0 + side * (1.7 + 8.0 * away) * grown, hub.1), radius));
            }
        }
    }
    nearest
}

fn line(p: Point, look: &Look) -> f32 {
    if look.line <= 0.0 {
        return f32::INFINITY;
    }
    let (hub, reach) = (hub(look), 9.5 * eased(look.line));
    stroke(p, (hub.0 - reach, hub.1), (hub.0 + reach, hub.1), 1.2)
}

#[derive(Default)]
struct Pixel {
    color: Color,
    alpha: f32,
}

impl Pixel {
    /// Over what is there.
    fn paint(&mut self, color: Color, alpha: f32) {
        let all = alpha + self.alpha * (1.0 - alpha);
        if all > 0.0 {
            for (mine, new) in self.color.iter_mut().zip(color) {
                *mine = (new * alpha + *mine * self.alpha * (1.0 - alpha)) / all;
            }
        }
        self.alpha = all;
    }

    fn bytes(&self) -> [u8; 4] {
        let byte = |part: f32| (part * 255.0).round() as u8;
        [byte(self.alpha), byte(self.color[0]), byte(self.color[1]), byte(self.color[2])]
    }
}
