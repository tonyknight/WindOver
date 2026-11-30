//! Geometry and action rules for WindOver.
//!
//! The screen-to-screen behaviour follows the original WindowShift build:
//! a window keeps its relative place inside the source display's visible area,
//! is optionally rescaled, and is clamped into the destination visible area.
//! The formulas below are written from the original machine code (see
//! MECHANICS.md) — none of the original source has been copied.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn min_x(self) -> f64 {
        self.x
    }
    pub fn max_x(self) -> f64 {
        self.x + self.w
    }
    pub fn min_y(self) -> f64 {
        self.y
    }
    pub fn max_y(self) -> f64 {
        self.y + self.h
    }
    pub fn center(self) -> Point {
        Point {
            x: self.x + self.w / 2.0,
            y: self.y + self.h / 2.0,
        }
    }
    pub fn contains(self, p: Point) -> bool {
        p.x >= self.min_x() && p.x <= self.max_x() && p.y >= self.min_y() && p.y <= self.max_y()
    }
    pub fn intersection(self, other: Rect) -> Option<Rect> {
        let x0 = self.min_x().max(other.min_x());
        let y0 = self.min_y().max(other.min_y());
        let x1 = self.max_x().min(other.max_x());
        let y1 = self.max_y().min(other.max_y());
        if x1 <= x0 || y1 <= y0 {
            None
        } else {
            Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
        }
    }
    pub fn area(self) -> f64 {
        (self.w.max(0.0)) * (self.h.max(0.0))
    }
    pub fn inset(self, d: f64) -> Rect {
        Rect::new(self.x + d, self.y + d, (self.w - 2.0 * d).max(0.0), (self.h - 2.0 * d).max(0.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub const ALL: [Direction; 4] = [
        Direction::Left,
        Direction::Right,
        Direction::Up,
        Direction::Down,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Direction::Left => "Left screen",
            Direction::Right => "Right screen",
            Direction::Up => "Upper screen",
            Direction::Down => "Lower screen",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Direction::Left => "Left",
            Direction::Right => "Right",
            Direction::Up => "Up",
            Direction::Down => "Down",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResizeMode {
    /// Keep the same size in points.
    Logical,
    /// Scale to occupy the same fraction of the destination display.
    Relative,
    /// Scale so the apparent physical size stays the same.
    Physical,
}

impl Default for ResizeMode {
    fn default() -> Self {
        Self::Logical
    }
}

impl ResizeMode {
    pub const ALL: [ResizeMode; 3] = [
        ResizeMode::Logical,
        ResizeMode::Relative,
        ResizeMode::Physical,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ResizeMode::Logical => "Keep same size",
            ResizeMode::Relative => "Resize proportionally",
            ResizeMode::Physical => "Keep physical size",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            ResizeMode::Logical => "Same size",
            ResizeMode::Relative => "Proportional",
            ResizeMode::Physical => "Physical size",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            ResizeMode::Logical => {
                "Window dimensions in points stay the same; the content keeps its size."
            }
            ResizeMode::Relative => {
                "The window occupies about the same fraction of the destination display."
            }
            ResizeMode::Physical => {
                "The window keeps roughly its real-world size on displays with different densities."
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    pub index: usize,
    pub id: u32,
    pub name: String,
    pub frame: Rect,
    pub visible: Rect,
    pub scale: f64,
    /// Physical panel size in millimetres, already rotated to match `frame`
    /// (original `physicalSize`, built by sub_10000417c from
    /// `CGDisplayScreenSize` + `CGDisplayRotation`). `frame` is in points, so
    /// `physical / frame` is millimetres per point.
    pub physical: Size,
    pub primary: bool,
    pub builtin: bool,
}

impl Display {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn resolution(&self) -> String {
        let w = (self.frame.w * self.scale).round() as i64;
        let h = (self.frame.h * self.scale).round() as i64;
        format!("{w} × {h}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    MoveLeft,
    MoveRight,
    MoveUp,
    MoveDown,
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    Maximize,
    Center,
    FillScreen,
    NextDisplay,
    PreviousDisplay,
    Restore,
}

impl Action {
    pub const ALL: [Action; 14] = [
        Action::MoveLeft,
        Action::MoveRight,
        Action::MoveUp,
        Action::MoveDown,
        Action::LeftHalf,
        Action::RightHalf,
        Action::TopHalf,
        Action::BottomHalf,
        Action::Maximize,
        Action::Center,
        Action::FillScreen,
        Action::NextDisplay,
        Action::PreviousDisplay,
        Action::Restore,
    ];

    pub const DISPLAY_ACTIONS: [Action; 4] = [
        Action::MoveLeft,
        Action::MoveRight,
        Action::MoveUp,
        Action::MoveDown,
    ];

    pub const ARRANGE_ACTIONS: [Action; 6] = [
        Action::LeftHalf,
        Action::RightHalf,
        Action::TopHalf,
        Action::BottomHalf,
        Action::Maximize,
        Action::Center,
    ];

    pub const EXTRA_ACTIONS: [Action; 4] = [
        Action::FillScreen,
        Action::PreviousDisplay,
        Action::NextDisplay,
        Action::Restore,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Action::MoveLeft => "Move to left screen",
            Action::MoveRight => "Move to right screen",
            Action::MoveUp => "Move to upper screen",
            Action::MoveDown => "Move to lower screen",
            Action::LeftHalf => "Left half",
            Action::RightHalf => "Right half",
            Action::TopHalf => "Top half",
            Action::BottomHalf => "Bottom half",
            Action::Maximize => "Maximize",
            Action::Center => "Center",
            Action::FillScreen => "Fill screen",
            Action::NextDisplay => "Next display",
            Action::PreviousDisplay => "Previous display",
            Action::Restore => "Restore last frame",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Action::MoveLeft => "Left screen",
            Action::MoveRight => "Right screen",
            Action::MoveUp => "Upper screen",
            Action::MoveDown => "Lower screen",
            Action::LeftHalf => "Left half",
            Action::RightHalf => "Right half",
            Action::TopHalf => "Top half",
            Action::BottomHalf => "Bottom half",
            Action::Maximize => "Maximize",
            Action::Center => "Center",
            Action::FillScreen => "Fill screen",
            Action::NextDisplay => "Next display",
            Action::PreviousDisplay => "Previous display",
            Action::Restore => "Restore",
        }
    }

    pub fn group(self) -> &'static str {
        match self {
            Action::MoveLeft | Action::MoveRight | Action::MoveUp | Action::MoveDown => {
                "Display moves"
            }
            Action::LeftHalf
            | Action::RightHalf
            | Action::TopHalf
            | Action::BottomHalf
            | Action::Maximize
            | Action::Center
            | Action::FillScreen => "Window layouts",
            Action::NextDisplay | Action::PreviousDisplay => "Across displays",
            Action::Restore => "Undo",
        }
    }

    pub fn direction(self) -> Option<Direction> {
        match self {
            Action::MoveLeft => Some(Direction::Left),
            Action::MoveRight => Some(Direction::Right),
            Action::MoveUp => Some(Direction::Up),
            Action::MoveDown => Some(Direction::Down),
            _ => None,
        }
    }

    pub fn default_shortcut(self) -> Shortcut {
        let (code, key) = match self {
            Action::MoveLeft => (123, "ArrowLeft"),
            Action::MoveRight => (124, "ArrowRight"),
            Action::MoveUp => (126, "ArrowUp"),
            Action::MoveDown => (125, "ArrowDown"),
            Action::LeftHalf => (18, "1"),
            Action::RightHalf => (19, "2"),
            Action::TopHalf => (20, "3"),
            Action::BottomHalf => (21, "4"),
            Action::Maximize => (46, "M"),
            Action::Center => (8, "C"),
            Action::NextDisplay => (45, "N"),
            Action::PreviousDisplay => (35, "P"),
            Action::FillScreen => (3, "F"),
            Action::Restore => (6, "Z"),
        };
        Shortcut {
            key_code: code,
            key: key.to_string(),
            ctrl: true,
            alt: true,
            shift: false,
            cmd: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shortcut {
    pub key_code: u32,
    pub key: String,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub cmd: bool,
}

impl Shortcut {
    pub fn is_set(&self) -> bool {
        !self.key.is_empty()
    }

    pub fn modifiers_label(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Opt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.cmd {
            parts.push("Cmd");
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("{}+", parts.join("+"))
        }
    }

    pub fn display(&self) -> String {
        if !self.is_set() {
            return "Not set".to_string();
        }
        let key = match self.key.as_str() {
            "ArrowLeft" => "Left",
            "ArrowRight" => "Right",
            "ArrowUp" => "Up",
            "ArrowDown" => "Down",
            "Return" => "Return",
            "Space" => "Space",
            "Escape" => "Esc",
            "Tab" => "Tab",
            other => other,
        };
        format!("{}{}", self.modifiers_label(), key)
    }

    pub fn carbon_modifiers(&self) -> u32 {
        let mut m = 0;
        if self.cmd {
            m |= 1 << 8;
        }
        if self.shift {
            m |= 1 << 9;
        }
        if self.alt {
            m |= 1 << 11;
        }
        if self.ctrl {
            m |= 1 << 12;
        }
        m
    }

    pub fn has_modifier(&self) -> bool {
        self.ctrl || self.alt || self.shift || self.cmd
    }
}

impl Default for Shortcut {
    fn default() -> Self {
        Self {
            key_code: 0,
            key: String::new(),
            ctrl: false,
            alt: false,
            shift: false,
            cmd: false,
        }
    }
}

/// Original WindowShift mapping helper (sub_100004fdc, called twice by
/// sub_100004cdc — once per axis).
///
/// Maps the window interval `[a0,a1]` from the source interval `[b0,b1]`
/// into the destination interval `[c0,c1]` for a window of length `size`.
/// The original has four cases, in this order:
///
/// 1. fully inside: use the free-travel fraction;
/// 2. hangs past the low (left/top) edge: `c0 - (overhang / width) * size`;
/// 3. hangs past the high (right/bottom) edge: `c1 - (1 - overhang / width) * size`;
/// 4. spans both edges: map the centre and subtract half the new size.
///
/// Cases 2 and 3 use the *fraction of the window* that lies beyond the edge, so
/// they also work when the new size differs from the old one.
pub fn map_interval(a0: f64, a1: f64, b0: f64, b1: f64, c0: f64, c1: f64, size: f64) -> f64 {
    let gap = a1 - a0;
    if gap <= 0.0 {
        return c0 + ((c1 - c0) - size) * 0.5;
    }

    let past_low = a0 < b0;
    let past_high = a1 > b1;

    if !past_low && !past_high {
        // Window fully inside the source display (sub_100004fe8 path).
        let available = (b1 - b0) - gap;
        let fraction = if available > 0.0 {
            (a0 - b0) / available
        } else {
            0.5
        };
        c0 + ((c1 - c0) - size) * fraction
    } else if past_low && !past_high {
        // Window hangs past the low edge (sub_100005054 path):
        // c0 - ((b0 - a0) / gap) * size.
        let overhang_fraction = (b0 - a0) / gap;
        c0 - overhang_fraction * size
    } else if !past_low && past_high {
        // Window hangs past the high edge (sub_100005008 path):
        // c1 - (1 - ((a1 - b1) / gap)) * size.
        let overhang_fraction = (a1 - b1) / gap;
        c1 - (1.0 - overhang_fraction) * size
    } else {
        // Window spans the whole source display (sub_100005068 path).
        let window_center = (a0 + a1) / 2.0;
        let source_center = (b0 + b1) / 2.0;
        let target_center = (c0 + c1) / 2.0;
        let fraction = (window_center - source_center) / (b1 - b0);
        target_center + (c1 - c0) * fraction - size / 2.0
    }
}

pub fn overlap_x(a: Rect, b: Rect) -> f64 {
    a.max_x().min(b.max_x()) - a.min_x().max(b.min_x())
}

pub fn overlap_y(a: Rect, b: Rect) -> f64 {
    a.max_y().min(b.max_y()) - a.min_y().max(b.min_y())
}

fn center_distance(a: Rect, b: Rect) -> f64 {
    let ca = a.center();
    let cb = b.center();
    ((ca.x - cb.x).powi(2) + (ca.y - cb.y).powi(2)).sqrt()
}

/// The screen under the top middle of the window, else the one sharing the
/// most area with it (original: sub_100017304).
///
/// The original returns the first display in system order whose frame contains
/// the probe point `(window.midX, window.minY)`; it does not compare areas in
/// that branch. Only when no frame contains the point does it scan every
/// display and keep the largest intersection area.
pub fn display_for_window(window: Rect, displays: &[Display]) -> Option<usize> {
    if displays.is_empty() {
        return None;
    }
    let probe = Point {
        x: window.x + window.w / 2.0,
        y: window.y,
    };
    for (i, d) in displays.iter().enumerate() {
        if d.frame.contains(probe) {
            return Some(i);
        }
    }

    let mut best: Option<(usize, f64)> = None;
    for (i, d) in displays.iter().enumerate() {
        let area = window
            .intersection(d.frame)
            .map(|r| r.area())
            .unwrap_or(0.0);
        if best.map(|(_, a)| area > a).unwrap_or(true) {
            best = Some((i, area));
        }
    }
    best.map(|(i, _)| i).or(Some(0))
}

fn in_direction(candidate: &Display, source: &Display, dir: Direction) -> bool {
    let c = candidate.frame.center();
    let s = source.frame.center();
    match dir {
        Direction::Left => c.x < s.x && overlap_y(candidate.frame, source.frame) > 0.0,
        Direction::Right => c.x > s.x && overlap_y(candidate.frame, source.frame) > 0.0,
        // AX/CoreGraphics screen space is top-left origin: smaller y is higher.
        Direction::Up => c.y < s.y && overlap_x(candidate.frame, source.frame) > 0.0,
        Direction::Down => c.y > s.y && overlap_x(candidate.frame, source.frame) > 0.0,
    }
}

/// Nearest display in the requested direction (original: sub_1000044cc and
/// sub_1000049a0). The original excludes every display whose frame equals the
/// source frame (CGRectEqualToRect), so mirrored displays are skipped too.
/// If nothing is in that direction, there is no move — it does not wrap.
pub fn target_display(
    source: usize,
    dir: Direction,
    displays: &[Display],
) -> Option<usize> {
    if displays.len() < 2 {
        return None;
    }
    let src = displays.get(source)?;
    displays
        .iter()
        .enumerate()
        .filter(|(_, d)| d.frame != src.frame)
        .filter(|(_, d)| in_direction(d, src, dir))
        .map(|(i, d)| (i, center_distance(d.frame, src.frame)))
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(i, _)| i)
}

pub fn scaled_size(
    width: f64,
    height: f64,
    source: &Display,
    target: &Display,
    mode: ResizeMode,
    keep_visible: bool,
) -> Size {
    let (mut w, mut h) = match mode {
        ResizeMode::Logical => (width, height),
        ResizeMode::Relative => {
            let sx = if source.visible.w > 0.0 {
                target.visible.w / source.visible.w
            } else {
                1.0
            };
            let sy = if source.visible.h > 0.0 {
                target.visible.h / source.visible.h
            } else {
                1.0
            };
            (width * sx, height * sy)
        }
        ResizeMode::Physical => {
            // Original sub_100005884 mode 2, per axis:
            //   (source physicalSize / source frame size)
            //   -----------------------------------------
            //   (target physicalSize / target frame size)
            // physicalSize (+0x48/+0x50) is millimetres from
            // CGDisplayScreenSize, rotated by CGDisplayRotation in
            // sub_10000417c; frame size (+0x08/+0x18) is in points. So this
            // is the ratio of millimetres per point, not a pixel ratio.
            // The original checks all four physical components are positive
            // before scaling, and leaves the size alone otherwise.
            let sw = source.frame.w;
            let sh = source.frame.h;
            let tw = target.frame.w;
            let th = target.frame.h;
            if source.physical.w > 0.0
                && source.physical.h > 0.0
                && target.physical.w > 0.0
                && target.physical.h > 0.0
                && sw > 0.0
                && sh > 0.0
                && tw > 0.0
                && th > 0.0
            {
                let rx = (source.physical.w / sw) / (target.physical.w / tw);
                let ry = (source.physical.h / sh) / (target.physical.h / th);
                (width * rx, height * ry)
            } else {
                (width, height)
            }
        }
    };

    if keep_visible {
        // 0x100005958: max(size, 1), then min(that, destination visible size).
        w = w.max(1.0).min(target.visible.w);
        h = h.max(1.0).min(target.visible.h);
    }
    Size { w, h }
}

/// Keep-visible origin clamp, exactly as sub_100004cdc orders it:
/// `min(max(origin, low), high - size)`. When the window is wider than the
/// destination (possible for a non-resizable window, where the original skips
/// the sizing routine) this pins the high edge, not the low one.
pub fn clamp_origin(origin: f64, low: f64, high: f64, size: f64) -> f64 {
    origin.max(low).min(high - size)
}

pub fn move_to_display(
    window: Rect,
    source: &Display,
    target: &Display,
    mode: ResizeMode,
    keep_visible: bool,
) -> Rect {
    let size = scaled_size(window.w, window.h, source, target, mode, keep_visible);
    let mut x = map_interval(
        window.min_x(),
        window.max_x(),
        source.visible.min_x(),
        source.visible.max_x(),
        target.visible.min_x(),
        target.visible.max_x(),
        size.w,
    );
    let mut y = map_interval(
        window.min_y(),
        window.max_y(),
        source.visible.min_y(),
        source.visible.max_y(),
        target.visible.min_y(),
        target.visible.max_y(),
        size.h,
    );
    if keep_visible {
        x = clamp_origin(x, target.visible.min_x(), target.visible.max_x(), size.w);
        y = clamp_origin(y, target.visible.min_y(), target.visible.max_y(), size.h);
    }
    Rect::new(x, y, size.w, size.h)
}

pub fn arrange_frame(action: Action, window: Rect, display: &Display) -> Option<Rect> {
    let v = display.visible;
    let f = display.frame;
    let frame = match action {
        Action::LeftHalf => Rect::new(v.x, v.y, v.w / 2.0, v.h),
        Action::RightHalf => Rect::new(v.x + v.w / 2.0, v.y, v.w / 2.0, v.h),
        Action::TopHalf => Rect::new(v.x, v.y, v.w, v.h / 2.0),
        Action::BottomHalf => Rect::new(v.x, v.y + v.h / 2.0, v.w, v.h / 2.0),
        Action::Maximize => v,
        Action::Center => {
            let w = window.w.min(v.w);
            let h = window.h.min(v.h);
            Rect::new(v.x + (v.w - w) / 2.0, v.y + (v.h - h) / 2.0, w, h)
        }
        Action::FillScreen => f,
        _ => return None,
    };
    Some(frame)
}

pub fn next_display(current: usize, displays: &[Display], forward: bool) -> Option<usize> {
    if displays.len() < 2 {
        return None;
    }
    let n = displays.len();
    Some(if forward {
        (current + 1) % n
    } else {
        (current + n - 1) % n
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(index: usize, x: f64, y: f64, w: f64, h: f64) -> Display {
        Display {
            index,
            id: index as u32,
            name: format!("Display {}", index + 1),
            frame: Rect::new(x, y, w, h),
            visible: Rect::new(x, y, w, h - 25.0),
            scale: 1.0,
            physical: Size { w: w * 0.3, h: h * 0.3 },
            primary: index == 0,
            builtin: index == 0,
        }
    }

    #[test]
    fn fully_inside_maps_proportionally() {
        // A 400-wide window at 100 from the left in a 1000-wide display has
        // 100/600 of the free travel used. On a 500-wide display that is
        // 100/600 * 100 = 16.67 from the left.
        let x = map_interval(100.0, 500.0, 0.0, 1000.0, 0.0, 500.0, 400.0);
        assert!((x - 16.666_666).abs() < 0.001, "x={x}");
    }

    #[test]
    fn relative_resize_uses_visible_frame_ratio() {
        let a = display(0, 0.0, 0.0, 1000.0, 800.0);
        let b = display(1, 1000.0, 0.0, 500.0, 600.0);
        let s = scaled_size(800.0, 600.0, &a, &b, ResizeMode::Relative, false);
        assert!((s.w - 400.0).abs() < 0.001);
        assert!((s.h - 600.0 * 575.0 / 775.0).abs() < 0.001);
    }

    #[test]
    fn physical_resize_uses_physical_mm_ratio() {
        // sub_100005884 mode 2 uses physicalSize / frame size, i.e.
        // millimetres per point. Both displays report the same backing scale,
        // so the old pixels-per-point rule would wrongly return the size
        // unchanged. The real rule doubles it here.
        let mut a = display(0, 0.0, 0.0, 1000.0, 800.0);
        let mut b = display(1, 1000.0, 0.0, 500.0, 600.0);
        a.scale = 2.0;
        b.scale = 2.0;
        a.physical = Size { w: 600.0, h: 480.0 }; // 0.6 mm per point
        b.physical = Size { w: 150.0, h: 180.0 }; // 0.3 mm per point
        let s = scaled_size(800.0, 600.0, &a, &b, ResizeMode::Physical, false);
        assert!((s.w - 1600.0).abs() < 0.001, "w={}", s.w);
        assert!((s.h - 1200.0).abs() < 0.001, "h={}", s.h);
    }

    #[test]
    fn physical_resize_with_unknown_panel_size_keeps_size() {
        let mut a = display(0, 0.0, 0.0, 1000.0, 800.0);
        let mut b = display(1, 1000.0, 0.0, 500.0, 600.0);
        a.physical = Size { w: 0.0, h: 0.0 };
        b.physical = Size { w: 150.0, h: 180.0 };
        let s = scaled_size(800.0, 600.0, &a, &b, ResizeMode::Physical, false);
        assert!((s.w - 800.0).abs() < 0.001);
        assert!((s.h - 600.0).abs() < 0.001);
    }

    #[test]
    fn oversized_window_pins_the_high_edge() {
        // sub_100004cdc clamps as min(max(origin, low), high - size). A
        // non-resizable window bigger than the destination therefore keeps
        // its right/bottom edge on the destination's high edge.
        assert!((clamp_origin(50.0, 0.0, 800.0, 1000.0) + 200.0).abs() < 0.001);
        // Normal sizes behave as an ordinary clamp.
        assert!((clamp_origin(-10.0, 0.0, 800.0, 300.0) - 0.0).abs() < 0.001);
        assert!((clamp_origin(900.0, 0.0, 800.0, 300.0) - 500.0).abs() < 0.001);
    }

    #[test]
    fn target_screen_prefers_direction() {
        let a = display(0, 0.0, 0.0, 1000.0, 800.0);
        let b = display(1, 1000.0, 0.0, 1000.0, 800.0);
        let c = display(2, 2000.0, 0.0, 1000.0, 800.0);
        let ds = vec![a, b, c];
        assert_eq!(target_display(0, Direction::Right, &ds), Some(1));
        assert_eq!(target_display(1, Direction::Left, &ds), Some(0));
    }

    #[test]
    fn near_edge_keeps_the_same_overhang() {
        // 100 points of a 1000-point window hang off the left edge. The
        // original's sub_100005054 branch puts the same 100-point overhang
        // past the destination's left edge: 2000 - 100 = 1900.
        let x = map_interval(-100.0, 900.0, 0.0, 1000.0, 2000.0, 3000.0, 1000.0);
        assert!((x - 1900.0).abs() < 0.001, "x={x}");
    }

    #[test]
    fn far_edge_keeps_the_same_overhang() {
        // 100 points hang off the right edge. sub_100005008 maps that to
        // 3000 - (1 - 0.1) * 1000 = 2100, i.e. 100 past the right edge.
        let x = map_interval(100.0, 1100.0, 0.0, 1000.0, 2000.0, 3000.0, 1000.0);
        assert!((x - 2100.0).abs() < 0.001, "x={x}");
    }

    #[test]
    fn spanning_window_maps_by_its_center() {
        // A window wider than the source is centered when the centers match:
        // target center 2500 minus half the 1000-point size = 2000.
        let x = map_interval(-100.0, 1100.0, 0.0, 1000.0, 2000.0, 3000.0, 1000.0);
        assert!((x - 2000.0).abs() < 0.001, "x={x}");
    }

    #[test]
    fn first_containing_display_is_the_source() {
        let a = display(0, 0.0, 0.0, 1000.0, 800.0);
        let b = display(1, 0.0, 0.0, 1000.0, 600.0);
        let ds = vec![a, b];
        // Both contain the probe at (500, 100); the original returns the first.
        assert_eq!(display_for_window(Rect::new(0.0, 100.0, 1000.0, 300.0), &ds), Some(0));
    }

    #[test]
    fn mirrored_display_is_not_a_destination() {
        let a = display(0, 0.0, 0.0, 1000.0, 800.0);
        let b = display(1, 1000.0, 0.0, 1000.0, 800.0);
        let mirror = display(2, 1000.0, 0.0, 1000.0, 800.0);
        let ds = vec![a, b, mirror];
        // b and mirror share a frame; the original's CGRectEqualToRect filter
        // removes both when b is the source, leaving nothing to the right.
        assert_eq!(target_display(1, Direction::Right, &ds), None);
    }

    #[test]
    fn keep_visible_clamps_into_target() {
        let a = display(0, 0.0, 0.0, 2000.0, 1200.0);
        let b = display(1, 2000.0, 0.0, 800.0, 600.0);
        let r = move_to_display(
            Rect::new(0.0, 0.0, 2000.0, 1200.0),
            &a,
            &b,
            ResizeMode::Logical,
            true,
        );
        assert!(r.w <= b.visible.w + 0.001);
        assert!(r.h <= b.visible.h + 0.001);
        assert!(r.x >= b.visible.x - 0.001);
    }
}
