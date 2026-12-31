//! Integer screen geometry primitives shared by capture, picker and editor code.

use std::fmt;

/// A pixel rectangle in virtual-screen coordinates.
///
/// `x` and `y` may be negative for monitors positioned left of / above the
/// primary display. `width` and `height` are unsigned and may be zero for
/// degenerate rectangles produced by a click without drag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self { x, y, width, height }
    }

    /// Build a normalized rectangle from two arbitrary corners.
    pub fn from_corners(x1: i32, y1: i32, x2: i32, y2: i32) -> Self {
        let left = x1.min(x2);
        let top = y1.min(y2);
        let right = x1.max(x2);
        let top_bottom = y1.max(y2);
        Self {
            x: left,
            y: top,
            width: (right - left).unsigned_abs(),
            height: (top_bottom - top).unsigned_abs(),
        }
    }

    pub const fn right(&self) -> i32 {
        self.x.saturating_add(self.width as i32)
    }

    pub const fn bottom(&self) -> i32 {
        self.y.saturating_add(self.height as i32)
    }

    pub const fn center(&self) -> (i32, i32) {
        (
            self.x.saturating_add(self.width as i32 / 2),
            self.y.saturating_add(self.height as i32 / 2),
        )
    }

    pub const fn area(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    /// Intersection of two rectangles, or `None` when they do not overlap.
    pub fn intersect(&self, other: &Rect) -> Option<Rect> {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= left || bottom <= top {
            None
        } else {
            Some(Rect::new(left, top, (right - left) as u32, (bottom - top) as u32))
        }
    }

    /// Trim this rectangle so it lies inside `bounds`, keeping its position.
    pub fn clamp_to(&self, bounds: &Rect) -> Rect {
        self.intersect(bounds).unwrap_or_default()
    }

    /// Clamp a rectangle to `bounds`, shifting it when it is too large or
    /// starts outside, so the returned rect is always fully contained.
    pub fn fit_inside(&self, bounds: &Rect) -> Rect {
        let width = self.width.min(bounds.width);
        let height = self.height.min(bounds.height);
        let max_x = bounds.right().saturating_sub(width as i32);
        let max_y = bounds.bottom().saturating_sub(height as i32);
        Rect::new(
            self.x.clamp(bounds.x, max_x.max(bounds.x)),
            self.y.clamp(bounds.y, max_y.max(bounds.y)),
            width,
            height,
        )
    }

    /// Translate the rectangle by a delta.
    pub const fn translated(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(
            self.x.saturating_add(dx),
            self.y.saturating_add(dy),
            self.width,
            self.height,
        )
    }

    /// Expand on all sides by `amount` pixels (negative values shrink it).
    pub fn inflate(&self, amount: i32) -> Rect {
        let width = (self.width as i64 + 2 * amount as i64).max(0) as u32;
        let height = (self.height as i64 + 2 * amount as i64).max(0) as u32;
        Rect::new(
            self.x.saturating_sub(amount),
            self.y.saturating_sub(amount),
            width,
            height,
        )
    }

    /// Bounding box that contains both rectangles (ignoring empty rectangles
    /// unless both are empty).
    pub fn union(&self, other: &Rect) -> Rect {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Rect::new(left, top, (right - left) as u32, (bottom - top) as u32)
    }

    /// Format as X11 offset syntax: `WxH+X+Y` (negative offsets valid).
    pub fn x11_geometry(&self) -> String {
        format!("{}x{}+{}+{}", self.width, self.height, self.x, self.y)
    }

    /// Parse the `<x>,<y>,<w>,<h>` form used on the Reelix CLI and picker output.
    /// Whitespace around numbers is ignored.
    pub fn parse(input: &str) -> Result<Rect, String> {
        let parts: Vec<&str> = input.split(',').map(str::trim).collect();
        if parts.len() != 4 {
            return Err(format!(
                "expected X,Y,W,H (for example 0,0,1280,720), got '{input}'"
            ));
        }
        let x = parts[0]
            .parse::<i32>()
            .map_err(|_| format!("invalid x coordinate '{}'", parts[0]))?;
        let y = parts[1]
            .parse::<i32>()
            .map_err(|_| format!("invalid y coordinate '{}'", parts[1]))?;
        let width = parts[2]
            .parse::<u32>()
            .map_err(|_| format!("invalid width '{}'", parts[2]))?;
        let height = parts[3]
            .parse::<u32>()
            .map_err(|_| format!("invalid height '{}'", parts[3]))?;
        if width == 0 || height == 0 {
            return Err("region width and height must be greater than zero".to_string());
        }
        Ok(Rect::new(x, y, width, height))
    }
}

impl fmt::Display for Rect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{},{},{},{}", self.x, self.y, self.width, self.height)
    }
}

impl std::str::FromStr for Rect {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Rect::parse(s)
    }
}

/// Return the index of the topmost rectangle containing `(x, y)`.
/// `rects` must be ordered from topmost to bottommost (as `_NET_CLIENT_LIST_STACKING`
/// is). Ties are resolved in favor of the first (topmost) entry.
pub fn topmost_at(rects: &[Rect], x: i32, y: i32) -> Option<usize> {
    rects.iter().position(|rect| rect.contains(x, y))
}

/// Enumerate non-empty rectangles ordered topmost-first.
pub fn selectable(rects: &[Rect]) -> Vec<Rect> {
    rects.iter().copied().filter(|r| !r.is_empty()).collect()
}

/// Parse the geometry portion of `xrandr --current` output, e.g.
/// `DVI-I-1 connected primary 1600x900+0+0 ...`.
///
/// Returns `(name, width, height, x, y)` for every connected output with a
/// current mode. Disconnected outputs and outputs without a geometry token are
/// skipped.
pub fn parse_xrandr_geometry(output: &str) -> Vec<(String, Rect)> {
    let mut monitors = Vec::new();
    for line in output.lines() {
        let mut words = line.split_whitespace();
        let Some(name) = words.next() else { continue };
        let Some(state) = words.next() else { continue };
        if state != "connected" {
            continue;
        }
        for token in words {
            if let Some(rect) = parse_xrandr_token(token) {
                monitors.push((name.to_string(), rect));
                break;
            }
        }
    }
    monitors
}

/// Parse `1600x900+0+0`, `1600x900-1920+0` or `1600x900-1920-100`.
fn parse_xrandr_token(token: &str) -> Option<Rect> {
    let bytes = token.as_bytes();
    let mut pos = 0;
    let read_digits = |pos: &mut usize| -> Option<&str> {
        let start = *pos;
        while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
            *pos += 1;
        }
        if *pos == start {
            None
        } else {
            Some(&token[start..*pos])
        }
    };
    let width: u32 = read_digits(&mut pos)?.parse().ok()?;
    if *bytes.get(pos)? != b'x' {
        return None;
    }
    pos += 1;
    let height: u32 = read_digits(&mut pos)?.parse().ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    let read_offset = |pos: &mut usize| -> Option<i32> {
        let sign = match *bytes.get(*pos)? {
            b'+' => 1i64,
            b'-' => -1i64,
            _ => return None,
        };
        *pos += 1;
        let value: i64 = read_digits(pos)?.parse().ok()?;
        i32::try_from(sign * value).ok()
    };
    let x = read_offset(&mut pos)?;
    let y = read_offset(&mut pos)?;
    Some(Rect::new(x, y, width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_corners_normalizes_any_drag_direction() {
        let expected = Rect::new(10, 20, 90, 80);
        assert_eq!(Rect::from_corners(10, 20, 100, 100), expected);
        assert_eq!(Rect::from_corners(100, 100, 10, 20), expected);
        assert_eq!(Rect::from_corners(100, 20, 10, 100), expected);
        assert_eq!(Rect::from_corners(10, 100, 100, 20), expected);
    }

    #[test]
    fn contains_uses_half_open_bounds() {
        let r = Rect::new(10, 10, 100, 50);
        assert!(r.contains(10, 10));
        assert!(r.contains(109, 59));
        assert!(!r.contains(110, 59));
        assert!(!r.contains(10, 60));
        assert!(!r.contains(9, 10));
    }

    #[test]
    fn intersect_and_clamp() {
        let a = Rect::new(0, 0, 100, 100);
        let b = Rect::new(50, 60, 100, 100);
        assert_eq!(a.intersect(&b), Some(Rect::new(50, 60, 50, 40)));
        assert_eq!(a.intersect(&Rect::new(200, 200, 10, 10)), None);
        assert_eq!(Rect::new(-20, -10, 50, 50).clamp_to(&a), Rect::new(0, 0, 30, 40));
        assert_eq!(Rect::new(100, 100, 50, 50).clamp_to(&a), Rect::default());
    }

    #[test]
    fn fit_inside_shifts_large_or_outside_rects() {
        let bounds = Rect::new(0, 0, 1600, 900);
        assert_eq!(
            Rect::new(1500, 800, 300, 300).fit_inside(&bounds),
            Rect::new(1300, 600, 300, 300)
        );
        assert_eq!(
            Rect::new(-50, -50, 200, 200).fit_inside(&bounds),
            Rect::new(0, 0, 200, 200)
        );
        assert_eq!(Rect::new(0, 0, 5000, 5000).fit_inside(&bounds), bounds);
    }

    #[test]
    fn union_and_inflate() {
        let a = Rect::new(10, 10, 20, 20);
        let b = Rect::new(50, 5, 10, 40);
        assert_eq!(a.union(&b), Rect::new(10, 5, 50, 40));
        assert_eq!(Rect::default().union(&a), a);
        assert_eq!(Rect::new(5, 5, 10, 10).inflate(2), Rect::new(3, 3, 14, 14));
        assert!(Rect::new(5, 5, 2, 2).inflate(-5).is_empty());
    }

    #[test]
    fn parse_and_display_round_trip() {
        let r = Rect::parse(" 12, -4, 800, 600 ").unwrap();
        assert_eq!(r, Rect::new(12, -4, 800, 600));
        assert_eq!(r.to_string(), "12,-4,800,600");
        assert_eq!("12,-4,800,600".parse::<Rect>().unwrap(), r);
        assert!(Rect::parse("1,2,3").is_err());
        assert!(Rect::parse("1,2,0,4").is_err());
        assert!(Rect::parse("a,2,3,4").is_err());
        assert!(Rect::parse("1,2,-3,4").is_err());
    }

    #[test]
    fn x11_geometry_formats_offsets() {
        assert_eq!(Rect::new(12, 30, 640, 480).x11_geometry(), "640x480+12+30");
        assert_eq!(Rect::new(-10, 0, 640, 480).x11_geometry(), "640x480+-10+0");
    }

    #[test]
    fn xrandr_parser_handles_multiple_outputs_and_negative_offsets() {
        let sample = "\
Screen 0: minimum 320 x 200, current 3520 x 1080, maximum 16384 x 16384
DP-1 disconnected (normal left inverted right x axis y axis)
DVI-I-1 connected primary 1600x900+0+0 (normal left inverted right x axis y axis) 462mm x 272mm
HDMI-A-0 connected 1920x1080+1600+0 (normal left inverted right x axis y axis) 527mm x 296mm
eDP-1 connected 1600x900-1600+0 left (normal)
";
        let monitors = parse_xrandr_geometry(sample);
        assert_eq!(
            monitors,
            vec![
                ("DVI-I-1".to_string(), Rect::new(0, 0, 1600, 900)),
                ("HDMI-A-0".to_string(), Rect::new(1600, 0, 1920, 1080)),
                ("eDP-1".to_string(), Rect::new(-1600, 0, 1600, 900)),
            ]
        );
    }

    #[test]
    fn xrandr_parser_handles_all_negative_offsets() {
        let sample = "DP-2 connected 1280x720-1280-100 (normal)\n";
        let monitors = parse_xrandr_geometry(sample);
        assert_eq!(
            monitors,
            vec![("DP-2".to_string(), Rect::new(-1280, -100, 1280, 720))]
        );
    }

    #[test]
    fn topmost_hit_testing_prefers_first_rect() {
        let rects = vec![Rect::new(0, 0, 100, 100), Rect::new(20, 20, 60, 60)];
        assert_eq!(topmost_at(&rects, 25, 25), Some(0));
        assert_eq!(topmost_at(&rects, 150, 150), None);
        assert_eq!(
            selectable(&[Rect::default(), Rect::new(1, 1, 2, 2)]),
            vec![Rect::new(1, 1, 2, 2)]
        );
    }
}
