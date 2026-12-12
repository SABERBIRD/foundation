//! Points, quadrilaterals and the smallest rectangle around a set of points.

/// A point on the picture, in pixels (x to the right, y down).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
    fn sub(self, o: Pt) -> Pt {
        Pt::new(self.x - o.x, self.y - o.y)
    }
    fn add(self, o: Pt) -> Pt {
        Pt::new(self.x + o.x, self.y + o.y)
    }
    fn mul(self, k: f32) -> Pt {
        Pt::new(self.x * k, self.y * k)
    }
    fn dot(self, o: Pt) -> f32 {
        self.x * o.x + self.y * o.y
    }
    pub fn dist(self, o: Pt) -> f32 {
        let d = self.sub(o);
        d.dot(d).sqrt()
    }
    /// The point at `t` (0 … 1) of the way from `self` to `o`.
    pub fn lerp(self, o: Pt, t: f32) -> Pt {
        self.add(o.sub(self).mul(t))
    }
}

/// Four corners in reading order: top left, top right, bottom right, bottom left.
pub type Quad = [Pt; 4];

fn cross(o: Pt, a: Pt, b: Pt) -> f32 {
    (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
}

/// The convex hull (Andrew's monotone chain), counter-clockwise, without repeated points.
pub fn convex_hull(mut pts: Vec<Pt>) -> Vec<Pt> {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let mut lower: Vec<Pt> = Vec::new();
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<Pt> = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// A rectangle that may be tilted: its centre, its unit direction along the first side and the lengths of
/// the two sides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub center: Pt,
    pub dir: Pt,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    /// The corners, in no particular order.
    pub fn corners(&self) -> [Pt; 4] {
        let n = Pt::new(-self.dir.y, self.dir.x);
        let (a, b) = (self.dir.mul(self.w / 2.0), n.mul(self.h / 2.0));
        let c = self.center;
        [
            c.sub(a).sub(b),
            c.add(a).sub(b),
            c.add(a).add(b),
            c.sub(a).add(b),
        ]
    }

    /// The same rectangle grown by `d` on every side.
    pub fn grown(&self, d: f32) -> Rect {
        Rect {
            w: self.w + 2.0 * d,
            h: self.h + 2.0 * d,
            ..*self
        }
    }

    pub fn short_side(&self) -> f32 {
        self.w.min(self.h)
    }
}

/// The smallest-area rectangle around the points (rotating calipers over the hull), as OpenCV's
/// `minAreaRect` finds it.
pub fn min_area_rect(points: &[Pt]) -> Rect {
    let hull = convex_hull(points.to_vec());
    match hull.len() {
        0 => {
            return Rect {
                center: Pt::default(),
                dir: Pt::new(1.0, 0.0),
                w: 0.0,
                h: 0.0,
            }
        }
        1 => {
            return Rect {
                center: hull[0],
                dir: Pt::new(1.0, 0.0),
                w: 0.0,
                h: 0.0,
            }
        }
        _ => {}
    }
    let mut best: Option<(f32, Rect)> = None;
    for i in 0..hull.len() {
        let e = hull[(i + 1) % hull.len()].sub(hull[i]);
        let len = e.dot(e).sqrt();
        if len == 0.0 {
            continue;
        }
        let e = e.mul(1.0 / len);
        let n = Pt::new(-e.y, e.x);
        let (mut e0, mut e1, mut n0, mut n1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for &p in &hull {
            let (pe, pn) = (p.dot(e), p.dot(n));
            e0 = e0.min(pe);
            e1 = e1.max(pe);
            n0 = n0.min(pn);
            n1 = n1.max(pn);
        }
        let area = (e1 - e0) * (n1 - n0);
        if best.as_ref().is_none_or(|(a, _)| area < *a - 1e-6) {
            let center = e.mul((e0 + e1) / 2.0).add(n.mul((n0 + n1) / 2.0));
            best = Some((
                area,
                Rect {
                    center,
                    dir: e,
                    w: e1 - e0,
                    h: n1 - n0,
                },
            ));
        }
    }
    best.map(|b| b.1).unwrap_or(Rect {
        center: hull[0],
        dir: Pt::new(1.0, 0.0),
        w: 0.0,
        h: 0.0,
    })
}

/// Four corners in reading order, as PaddleOCR's `get_mini_boxes` orders them: of the two leftmost points
/// the upper one is the top left, of the two rightmost the upper one is the top right.
pub fn order(mut pts: [Pt; 4]) -> Quad {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x));
    let (tl, bl) = if pts[1].y > pts[0].y {
        (pts[0], pts[1])
    } else {
        (pts[1], pts[0])
    };
    let (tr, br) = if pts[3].y > pts[2].y {
        (pts[2], pts[3])
    } else {
        (pts[3], pts[2])
    };
    [tl, tr, br, bl]
}

/// The area of a polygon (shoelace).
pub fn area(poly: &[Pt]) -> f32 {
    let mut s = 0.0;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        s += a.x * b.y - b.x * a.y;
    }
    s.abs() / 2.0
}

/// The length of a polygon's edge.
pub fn perimeter(poly: &[Pt]) -> f32 {
    (0..poly.len())
        .map(|i| poly[i].dist(poly[(i + 1) % poly.len()]))
        .sum()
}

/// Whether a point is inside a convex quadrilateral, or within `eps` of its edge.
pub fn inside(q: &Quad, p: Pt, eps: f32) -> bool {
    let sign = if cross(q[0], q[1], q[2]) >= 0.0 {
        1.0
    } else {
        -1.0
    };
    (0..4).all(|i| {
        let (a, b) = (q[i], q[(i + 1) % 4]);
        let len = a.dist(b).max(1e-6);
        sign * cross(a, b, p) / len >= -eps
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_tilted_rectangle() {
        // a 10 × 2 bar turned by 30 degrees
        let (c, s) = (30f32.to_radians().cos(), 30f32.to_radians().sin());
        let mut pts = Vec::new();
        for i in 0..=20 {
            for j in 0..=4 {
                let (x, y) = (i as f32 * 0.5 - 5.0, j as f32 * 0.5 - 1.0);
                pts.push(Pt::new(100.0 + x * c - y * s, 50.0 + x * s + y * c));
            }
        }
        let r = min_area_rect(&pts);
        let (long, short) = (r.w.max(r.h), r.w.min(r.h));
        assert!(
            (long - 10.0).abs() < 1e-3 && (short - 2.0).abs() < 1e-3,
            "{r:?}"
        );
        assert!((r.center.x - 100.0).abs() < 1e-3 && (r.center.y - 50.0).abs() < 1e-3);
        let q = order(r.corners());
        // reading order: the top-left corner is left of the top-right one and above the bottom-left one
        assert!(q[0].x < q[1].x && q[0].y < q[3].y && q[2].y > q[1].y);
        assert!((area(&q) - 20.0).abs() < 1e-2);
        assert!(inside(&q, Pt::new(100.0, 50.0), 0.0));
        assert!(!inside(&q, Pt::new(100.0, 54.0), 0.0));
    }

    #[test]
    fn a_square_is_its_own_rectangle() {
        let pts = [
            Pt::new(0.0, 0.0),
            Pt::new(4.0, 0.0),
            Pt::new(4.0, 3.0),
            Pt::new(0.0, 3.0),
            Pt::new(2.0, 1.0),
        ];
        let q = order(min_area_rect(&pts).corners());
        let want = [
            Pt::new(0.0, 0.0),
            Pt::new(4.0, 0.0),
            Pt::new(4.0, 3.0),
            Pt::new(0.0, 3.0),
        ];
        for (a, b) in q.iter().zip(want) {
            assert!(a.dist(b) < 1e-4, "{q:?}");
        }
        assert_eq!(perimeter(&q).round(), 14.0);
    }
}
