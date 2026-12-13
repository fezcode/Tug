//! Pure geometry: snapping, screen-edge zones and resize maths. No Win32 here, so it is all testable.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl Rect {
    pub const fn new(l: i32, t: i32, r: i32, b: i32) -> Self {
        Rect { l, t, r, b }
    }
    pub fn w(&self) -> i32 {
        self.r - self.l
    }
    pub fn h(&self) -> i32 {
        self.b - self.t
    }
    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.l + dx, self.t + dy, self.r + dx, self.b + dy)
    }
    /// Shrink by per-side amounts `[left, top, right, bottom]`.
    pub fn inset(&self, i: [i32; 4]) -> Rect {
        Rect::new(self.l + i[0], self.t + i[1], self.r - i[2], self.b - i[3])
    }
    /// Grow by per-side amounts `[left, top, right, bottom]`.
    pub fn outset(&self, i: [i32; 4]) -> Rect {
        Rect::new(self.l - i[0], self.t - i[1], self.r + i[2], self.b + i[3])
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.l && x < self.r && y >= self.t && y < self.b
    }
}

/// What a dragged window can stick to.
#[derive(Default, Debug)]
pub struct Targets {
    /// Snap to the inside of these (monitor work areas; other windows in "all" mode).
    pub inner: Vec<Rect>,
    /// Snap to the outside of these (other windows).
    pub outer: Vec<Rect>,
}

fn consider(best: &mut Option<i32>, delta: i32, th: i32) {
    if delta.abs() < th && best.map_or(true, |b| delta.abs() < b.abs()) {
        *best = Some(delta);
    }
}

/// Best correction along one axis. `lo/hi` are the window's edges on that axis, `plo/phi` its
/// extent on the other axis. Each target is `(lo, hi, perpendicular lo, perpendicular hi)`.
fn axis_delta(
    lo: i32,
    hi: i32,
    plo: i32,
    phi: i32,
    inner: impl Iterator<Item = (i32, i32, i32, i32)>,
    outer: impl Iterator<Item = (i32, i32, i32, i32)>,
    th: i32,
    move_lo: bool,
    move_hi: bool,
) -> i32 {
    let mut best = None;
    for (alo, ahi, aplo, aphi) in inner {
        if plo < aphi && phi > aplo {
            if move_lo {
                consider(&mut best, alo - lo, th);
            }
            if move_hi {
                consider(&mut best, ahi - hi, th);
            }
        }
    }
    for (olo, ohi, oplo, ophi) in outer {
        if plo < ophi + th && phi > oplo - th {
            if move_lo {
                consider(&mut best, ohi - lo, th);
            }
            if move_hi {
                consider(&mut best, olo - hi, th);
            }
        }
    }
    best.unwrap_or(0)
}

fn x_delta(r: Rect, t: &Targets, th: i32, lo: bool, hi: bool) -> i32 {
    axis_delta(
        r.l,
        r.r,
        r.t,
        r.b,
        t.inner.iter().map(|a| (a.l, a.r, a.t, a.b)),
        t.outer.iter().map(|a| (a.l, a.r, a.t, a.b)),
        th,
        lo,
        hi,
    )
}

fn y_delta(r: Rect, t: &Targets, th: i32, lo: bool, hi: bool) -> i32 {
    axis_delta(
        r.t,
        r.b,
        r.l,
        r.r,
        t.inner.iter().map(|a| (a.t, a.b, a.l, a.r)),
        t.outer.iter().map(|a| (a.t, a.b, a.l, a.r)),
        th,
        lo,
        hi,
    )
}

/// Snap a window that is being moved: the size never changes.
pub fn snap_move(r: Rect, t: &Targets, th: i32) -> Rect {
    r.offset(x_delta(r, t, th, true, true), y_delta(r, t, th, true, true))
}

/// Snap only the edges that are being dragged (`hx`/`hy` are -1, 0 or 1).
pub fn snap_resize(mut r: Rect, hx: i32, hy: i32, t: &Targets, th: i32) -> Rect {
    if hx < 0 {
        r.l += x_delta(r, t, th, true, false);
    } else if hx > 0 {
        r.r += x_delta(r, t, th, false, true);
    }
    if hy < 0 {
        r.t += y_delta(r, t, th, true, false);
    } else if hy > 0 {
        r.b += y_delta(r, t, th, false, true);
    }
    r
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Left,
    Right,
    Max,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Which screen-edge zone the cursor is in. `open` says, for `[left, top, right, bottom]`,
/// whether that edge of the monitor is a real outer edge (no other monitor beyond it), so that
/// dragging across monitors never triggers a zone.
pub fn aero_zone(x: i32, y: i32, mon: Rect, th: i32, open: [bool; 4]) -> Option<Zone> {
    if !mon.contains(x, y) {
        return None;
    }
    let cw = mon.w() / 8;
    let ch = mon.h() / 8;
    let near_l = open[0] && x < mon.l + th;
    let near_t = open[1] && y < mon.t + th;
    let near_r = open[2] && x >= mon.r - th;
    let near_b = open[3] && y >= mon.b - th;
    let top = y < mon.t + ch;
    let bottom = y >= mon.b - ch;
    let left = x < mon.l + cw;
    let right = x >= mon.r - cw;
    if near_l || near_r {
        return Some(match (near_l, top, bottom) {
            (true, true, _) => Zone::TopLeft,
            (true, _, true) => Zone::BottomLeft,
            (true, _, _) => Zone::Left,
            (false, true, _) => Zone::TopRight,
            (false, _, true) => Zone::BottomRight,
            (false, _, _) => Zone::Right,
        });
    }
    if near_t {
        return Some(if left {
            Zone::TopLeft
        } else if right {
            Zone::TopRight
        } else {
            Zone::Max
        });
    }
    if near_b {
        if left {
            return Some(Zone::BottomLeft);
        }
        if right {
            return Some(Zone::BottomRight);
        }
    }
    None
}

pub fn zone_rect(z: Zone, work: Rect) -> Rect {
    let mx = work.l + work.w() / 2;
    let my = work.t + work.h() / 2;
    match z {
        Zone::Max => work,
        Zone::Left => Rect::new(work.l, work.t, mx, work.b),
        Zone::Right => Rect::new(mx, work.t, work.r, work.b),
        Zone::TopLeft => Rect::new(work.l, work.t, mx, my),
        Zone::TopRight => Rect::new(mx, work.t, work.r, my),
        Zone::BottomLeft => Rect::new(work.l, my, mx, work.b),
        Zone::BottomRight => Rect::new(mx, my, work.r, work.b),
    }
}

/// Cell of a 3x3 grid over `r` that holds the point: each component is -1, 0 or 1.
pub fn grid_pos(r: Rect, x: i32, y: i32) -> (i32, i32) {
    let cell = |v: i32, lo: i32, len: i32| {
        if len <= 0 {
            0
        } else if (v - lo) * 3 < len {
            -1
        } else if (v - lo) * 3 >= len * 2 {
            1
        } else {
            0
        }
    };
    (cell(x, r.l, r.w()), cell(y, r.t, r.h()))
}

/// Quadrant of `r` that holds the point: each component is -1 or 1.
pub fn quadrant(r: Rect, x: i32, y: i32) -> (i32, i32) {
    (
        if x * 2 < r.l + r.r { -1 } else { 1 },
        if y * 2 < r.t + r.b { -1 } else { 1 },
    )
}

/// Move the grabbed edges by the cursor delta. With `center`, the opposite edges mirror the
/// movement so the window grows or shrinks around its middle.
pub fn resize(o: Rect, hx: i32, hy: i32, center: bool, dx: i32, dy: i32) -> Rect {
    let mut r = o;
    if hx < 0 {
        r.l += dx;
        if center {
            r.r -= dx;
        }
    } else if hx > 0 {
        r.r += dx;
        if center {
            r.l -= dx;
        }
    }
    if hy < 0 {
        r.t += dy;
        if center {
            r.b -= dy;
        }
    } else if hy > 0 {
        r.b += dy;
        if center {
            r.t -= dy;
        }
    }
    r
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub min_w: i32,
    pub min_h: i32,
    pub max_w: i32,
    pub max_h: i32,
}

/// Enforce size limits while keeping the edge that is not being dragged where it is.
pub fn clamp_size(mut r: Rect, hx: i32, hy: i32, center: bool, lim: &Limits) -> Rect {
    let w = r.w().clamp(lim.min_w, lim.max_w.max(lim.min_w));
    if w != r.w() {
        if center {
            let c = (r.l + r.r) / 2;
            r.l = c - w / 2;
            r.r = r.l + w;
        } else if hx < 0 {
            r.l = r.r - w;
        } else {
            r.r = r.l + w;
        }
    }
    let h = r.h().clamp(lim.min_h, lim.max_h.max(lim.min_h));
    if h != r.h() {
        if center {
            let c = (r.t + r.b) / 2;
            r.t = c - h / 2;
            r.b = r.t + h;
        } else if hy < 0 {
            r.t = r.b - h;
        } else {
            r.b = r.t + h;
        }
    }
    r
}

/// Where a window of a new size goes so that the cursor keeps its relative horizontal place
/// (used when a maximized or snapped window is dragged free).
pub fn restore_under_cursor(cur: (i32, i32), old: Rect, w: i32, h: i32) -> Rect {
    let fx = if old.w() > 0 {
        ((cur.0 - old.l) as f64 / old.w() as f64).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let l = cur.0 - (fx * w as f64).round() as i32;
    let off = (cur.1 - old.t).clamp(0, (h - 1).max(0));
    let t = cur.1 - off;
    Rect::new(l, t, l + w, t + h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0, 0, 1920, 1040);

    fn screen_only() -> Targets {
        Targets { inner: vec![SCREEN], outer: vec![] }
    }

    #[test]
    fn move_snaps_to_screen_edges() {
        let r = Rect::new(7, -5, 407, 295);
        assert_eq!(snap_move(r, &screen_only(), 20), Rect::new(0, 0, 400, 300));
        let r = Rect::new(1510, 735, 1910, 1035);
        assert_eq!(snap_move(r, &screen_only(), 20), Rect::new(1520, 740, 1920, 1040));
    }

    #[test]
    fn move_outside_threshold_is_untouched() {
        let r = Rect::new(20, 30, 420, 330);
        assert_eq!(snap_move(r, &screen_only(), 20), r);
        assert_eq!(snap_move(r, &screen_only(), 0), r);
    }

    #[test]
    fn move_picks_the_nearest_candidate() {
        // left edge is 12 from the screen edge, right edge is 3 from a window: the window wins
        let t = Targets { inner: vec![SCREEN], outer: vec![Rect::new(415, 0, 800, 600)] };
        let r = Rect::new(12, 100, 412, 400);
        assert_eq!(snap_move(r, &t, 20).l, 15);
    }

    #[test]
    fn move_snaps_to_the_outside_of_windows() {
        let other = Rect::new(500, 200, 900, 600);
        let t = Targets { inner: vec![], outer: vec![other] };
        // our left edge near their right edge
        assert_eq!(snap_move(Rect::new(906, 250, 1206, 450), &t, 20).l, 900);
        // our bottom edge near their top edge
        assert_eq!(snap_move(Rect::new(550, 0, 850, 190), &t, 20).b, 200);
    }

    #[test]
    fn move_ignores_windows_that_are_not_alongside() {
        let other = Rect::new(500, 200, 900, 600);
        let t = Targets { inner: vec![], outer: vec![other] };
        // x-aligned with their right edge but far below them
        let r = Rect::new(906, 900, 1206, 1000);
        assert_eq!(snap_move(r, &t, 20), r);
    }

    #[test]
    fn resize_only_moves_the_dragged_edge() {
        let r = Rect::new(300, 300, 1911, 700);
        let s = snap_resize(r, 1, 0, &screen_only(), 20);
        assert_eq!(s, Rect::new(300, 300, 1920, 700));
        let r = Rect::new(9, 9, 500, 500);
        let s = snap_resize(r, -1, -1, &screen_only(), 20);
        assert_eq!(s, Rect::new(0, 0, 500, 500));
        // dragging the right edge must not pull the left edge to the screen
        let r = Rect::new(9, 300, 500, 700);
        assert_eq!(snap_resize(r, 1, 0, &screen_only(), 20), r);
    }

    #[test]
    fn zones() {
        let m = Rect::new(0, 0, 1920, 1080);
        let open = [true; 4];
        assert_eq!(aero_zone(0, 500, m, 6, open), Some(Zone::Left));
        assert_eq!(aero_zone(1919, 500, m, 6, open), Some(Zone::Right));
        assert_eq!(aero_zone(900, 0, m, 6, open), Some(Zone::Max));
        assert_eq!(aero_zone(0, 0, m, 6, open), Some(Zone::TopLeft));
        assert_eq!(aero_zone(1919, 2, m, 6, open), Some(Zone::TopRight));
        assert_eq!(aero_zone(3, 1079, m, 6, open), Some(Zone::BottomLeft));
        assert_eq!(aero_zone(1919, 1079, m, 6, open), Some(Zone::BottomRight));
        assert_eq!(aero_zone(900, 1079, m, 6, open), None);
        assert_eq!(aero_zone(900, 500, m, 6, open), None);
    }

    #[test]
    fn zones_ignore_edges_shared_with_another_monitor() {
        let m = Rect::new(0, 0, 1920, 1080);
        let open = [true, true, false, true];
        assert_eq!(aero_zone(1919, 500, m, 6, open), None);
        assert_eq!(aero_zone(1919, 0, m, 6, open), Some(Zone::TopRight));
        assert_eq!(aero_zone(2500, 500, m, 6, [true; 4]), None);
    }

    #[test]
    fn zone_rects_tile_the_work_area() {
        let w = Rect::new(0, 0, 1920, 1040);
        assert_eq!(zone_rect(Zone::Left, w), Rect::new(0, 0, 960, 1040));
        assert_eq!(zone_rect(Zone::Right, w), Rect::new(960, 0, 1920, 1040));
        assert_eq!(zone_rect(Zone::BottomRight, w), Rect::new(960, 520, 1920, 1040));
        assert_eq!(zone_rect(Zone::Max, w), w);
    }

    #[test]
    fn grid_and_quadrant() {
        let r = Rect::new(100, 100, 400, 400);
        assert_eq!(grid_pos(r, 110, 110), (-1, -1));
        assert_eq!(grid_pos(r, 250, 250), (0, 0));
        assert_eq!(grid_pos(r, 390, 250), (1, 0));
        assert_eq!(grid_pos(r, 250, 399), (0, 1));
        assert_eq!(quadrant(r, 249, 251), (-1, 1));
    }

    #[test]
    fn resize_corner_and_center() {
        let o = Rect::new(100, 100, 500, 400);
        assert_eq!(resize(o, 1, 1, false, 30, -20), Rect::new(100, 100, 530, 380));
        assert_eq!(resize(o, -1, 0, false, 30, 99), Rect::new(130, 100, 500, 400));
        assert_eq!(resize(o, 1, -1, true, 10, -10), Rect::new(90, 90, 510, 410));
    }

    #[test]
    fn clamp_keeps_the_anchored_edge() {
        let lim = Limits { min_w: 200, min_h: 100, max_w: 1000, max_h: 800 };
        // left edge dragged far past the right edge
        let r = clamp_size(Rect::new(480, 100, 500, 400), -1, 0, false, &lim);
        assert_eq!(r, Rect::new(300, 100, 500, 400));
        // bottom edge dragged above the top
        let r = clamp_size(Rect::new(100, 100, 500, 50), 1, 1, false, &lim);
        assert_eq!(r, Rect::new(100, 100, 500, 200));
        // too wide
        let r = clamp_size(Rect::new(0, 0, 1500, 300), 1, 0, false, &lim);
        assert_eq!(r.w(), 1000);
        assert_eq!(r.l, 0);
        // symmetric shrink stays centred
        let r = clamp_size(Rect::new(290, 100, 310, 400), 1, 0, true, &lim);
        assert_eq!(r, Rect::new(200, 100, 400, 400));
    }

    #[test]
    fn restore_keeps_cursor_inside_the_window() {
        let max = Rect::new(-8, -8, 1928, 1048);
        let r = restore_under_cursor((960, 10), max, 800, 600);
        assert_eq!((r.w(), r.h()), (800, 600));
        assert!(r.contains(960, 10));
        assert_eq!(r.l, 560);
        // cursor at the far right keeps its relative place
        let r = restore_under_cursor((1900, 400), max, 800, 600);
        assert!(r.contains(1900, 400));
    }
}
