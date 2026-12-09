//! The line icons of the rail and the window, drawn with the painter on a 24-unit grid, as
//! in the mockup's SVGs.

use eframe::egui::{
    Color32, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2, epaint::PathShape, vec2,
};

/// The icons the shell draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Icon {
    /// A monitor: This PC, and a PC's avatar.
    Pc,
    /// Two chain links: Pairing.
    Link,
    /// Three monitors: Layout.
    Layout,
    /// A downward arrow into a tray: Transfers.
    Transfer,
    /// The JControl mark: two screens and an arrow.
    Mark,
    /// A robot head: MCP, and an agent's avatar.
    Agent,
    /// An "i" in a circle: About.
    Info,
    /// A shield with a tick: Permissions, on a Mac (M10-13).
    Shield,
}

/// Draws `icon` to fill `rect` (square), in `colour`.
pub(crate) fn paint(painter: &Painter, rect: Rect, icon: Icon, colour: Color32) {
    let k = rect.width().min(rect.height()) / 24.0;
    let o = rect.center() - vec2(12.0 * k, 12.0 * k);
    let p = |x: f32, y: f32| o + vec2(x * k, y * k);
    let width = if icon == Icon::Mark { 2.0 } else { 1.8 };
    let stroke = Stroke::new(width * k, colour);
    let round_rect = |x: f32, y: f32, w: f32, h: f32, r: f32| {
        painter.rect_stroke(
            Rect::from_min_size(p(x, y), vec2(w * k, h * k)),
            CornerRadius::same(radius(r * k)),
            stroke,
            StrokeKind::Middle,
        );
    };
    let line = |pts: &[(f32, f32)]| {
        let points: Vec<Pos2> = pts.iter().map(|&(x, y)| p(x, y)).collect();
        painter.add(PathShape::line(points, stroke));
    };
    match icon {
        Icon::Pc => {
            round_rect(3.0, 4.0, 18.0, 12.0, 2.0);
            line(&[(8.0, 20.0), (16.0, 20.0)]);
            line(&[(12.0, 16.0), (12.0, 20.0)]);
        }
        Icon::Link => {
            for centre in [(9.0, 15.0), (15.0, 9.0)] {
                let points = capsule(p(centre.0, centre.1), 10.5 * k, 5.6 * k);
                painter.add(PathShape::closed_line(points, stroke));
            }
        }
        Icon::Layout => {
            round_rect(2.5, 7.0, 9.0, 7.0, 1.0);
            round_rect(12.5, 5.0, 9.0, 7.0, 1.0);
            round_rect(12.5, 13.0, 6.0, 5.0, 1.0);
        }
        Icon::Transfer => {
            line(&[(12.0, 4.0), (12.0, 15.0)]);
            line(&[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)]);
            line(&[(5.0, 20.0), (19.0, 20.0)]);
        }
        Icon::Agent => {
            round_rect(4.0, 8.0, 16.0, 11.0, 3.0);
            line(&[(12.0, 8.0), (12.0, 4.5)]);
            line(&[(9.5, 16.0), (14.5, 16.0)]);
            painter.circle_filled(p(9.0, 13.0), 1.1 * k, colour);
            painter.circle_filled(p(15.0, 13.0), 1.1 * k, colour);
            painter.circle_stroke(p(12.0, 4.0), 1.0 * k, stroke);
        }
        Icon::Info => {
            painter.circle_stroke(p(12.0, 12.0), 9.0 * k, stroke);
            line(&[(12.0, 11.0), (12.0, 16.5)]);
            painter.circle_filled(p(12.0, 7.8), 1.1 * k, colour);
        }
        Icon::Shield => {
            let outline = [
                (12.0, 2.8),
                (19.5, 5.8),
                (19.5, 11.0),
                (18.6, 14.6),
                (16.2, 17.8),
                (12.0, 21.0),
                (7.8, 17.8),
                (5.4, 14.6),
                (4.5, 11.0),
                (4.5, 5.8),
            ];
            let points: Vec<Pos2> = outline.iter().map(|&(x, y)| p(x, y)).collect();
            painter.add(PathShape::closed_line(points, stroke));
            line(&[(8.6, 11.8), (11.0, 14.2), (15.6, 9.4)]);
        }
        Icon::Mark => {
            round_rect(2.0, 6.0, 8.0, 10.0, 1.5);
            round_rect(14.0, 6.0, 8.0, 10.0, 1.5);
            line(&[(8.0, 11.0), (16.0, 11.0)]);
            line(&[(13.5, 8.5), (16.0, 11.0), (13.5, 13.5)]);
        }
    }
}

/// A stadium of `length` and `width` centred on `centre`, on the 45° diagonal (lower left to
/// upper right), as one link of the chain.
fn capsule(centre: Pos2, length: f32, width: f32) -> Vec<Pos2> {
    let r = width / 2.0;
    let half = (length / 2.0 - r).max(0.0);
    let axis = Vec2::angled(-std::f32::consts::FRAC_PI_4);
    let normal = axis.rot90();
    let mut out = Vec::with_capacity(34);
    for (end, start_angle) in [(half, -90.0f32), (-half, 90.0f32)] {
        let c = centre + axis * end;
        for i in 0..=16u8 {
            let a = (start_angle + f32::from(i) * 180.0 / 16.0).to_radians();
            out.push(c + axis * (a.cos() * r) + normal * (a.sin() * r));
        }
    }
    out
}

fn radius(r: f32) -> u8 {
    r.round().clamp(0.0, 255.0) as u8
}

/// Where a square icon of `size` sits centred in `rect`.
pub(crate) fn centred(rect: Rect, size: f32) -> Rect {
    Rect::from_center_size(rect.center(), vec2(size, size))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn a_capsule_is_closed_and_symmetric() {
        let c = pos2(10.0, 10.0);
        let pts = capsule(c, 10.0, 4.0);
        assert_eq!(pts.len(), 34);
        let mean = pts.iter().fold(Vec2::ZERO, |acc, p| acc + p.to_vec2()) / pts.len() as f32;
        assert!((mean - c.to_vec2()).length() < 0.01);
        for p in &pts {
            assert!((*p - c).length() <= 5.0 + 1e-3);
        }
    }

    #[test]
    fn centred_keeps_the_centre() {
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(40.0, 20.0));
        let s = centred(r, 10.0);
        assert_eq!(s.center(), r.center());
        assert_eq!(s.size(), vec2(10.0, 10.0));
    }
}
