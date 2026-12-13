//! Logic bố cục: phát hiện đẩy chuột qua mép màn hình và con trỏ ảo trên máy nhận.

use std::time::{Duration, Instant};

use crate::protocol::Side;

/// Khoảng cách (px) từ mép khi đưa con trỏ trở về.
pub const RETURN_MARGIN: f64 = 2.0;
/// Sau khi đổi máy, bỏ qua mép trong khoảng này để tránh nảy qua lại.
pub const SWITCH_COOLDOWN: Duration = Duration::from_millis(600);

/// Phát hiện người dùng đẩy con trỏ vào cạnh nơi có máy kia.
#[derive(Debug, Clone)]
pub struct EdgeDetector {
    pub resistance: u32,
    hits: u32,
    cooldown_until: Option<Instant>,
}

impl EdgeDetector {
    pub fn new(resistance: u32) -> Self {
        Self { resistance: resistance.max(1), hits: 0, cooldown_until: None }
    }

    pub fn cooldown(&mut self, now: Instant) {
        self.hits = 0;
        self.cooldown_until = Some(now + SWITCH_COOLDOWN);
    }

    /// Trả về `Some(y_ratio)` khi đủ lực đẩy để chuyển sang máy kia.
    pub fn feed(&mut self, peer_side: Side, x: f64, y: f64, screen: (u32, u32), now: Instant) -> Option<f32> {
        if let Some(until) = self.cooldown_until {
            if now < until {
                self.hits = 0;
                return None;
            }
            self.cooldown_until = None;
        }
        let (w, h) = (screen.0 as f64, screen.1 as f64);
        let at_edge = match peer_side {
            Side::Left => x <= 0.5,
            Side::Right => x >= w - 1.5,
        };
        if !at_edge {
            self.hits = 0;
            return None;
        }
        self.hits += 1;
        if self.hits >= self.resistance {
            self.hits = 0;
            Some(ratio(y, h))
        } else {
            None
        }
    }
}

fn ratio(y: f64, h: f64) -> f32 {
    if h <= 1.0 { 0.5 } else { (y / (h - 1.0)).clamp(0.0, 1.0) as f32 }
}

pub fn center(screen: (u32, u32)) -> (f64, f64) {
    ((screen.0 / 2) as f64, (screen.1 / 2) as f64)
}

/// Vị trí đặt con trỏ trên máy điều khiển khi quyền điều khiển quay về.
pub fn return_position(peer_side: Side, y_ratio: f32, screen: (u32, u32)) -> (f64, f64) {
    let (w, h) = (screen.0 as f64, screen.1 as f64);
    let x = match peer_side {
        Side::Left => RETURN_MARGIN,
        Side::Right => (w - 1.0 - RETURN_MARGIN).max(0.0),
    };
    (x, (y_ratio.clamp(0.0, 1.0) as f64 * (h - 1.0)).round())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CursorStep {
    Move(f64, f64),
    /// Con trỏ đi qua cạnh quay về máy điều khiển.
    Leave(f32),
}

/// Con trỏ ảo trên máy nhận, cộng dồn chuyển động tương đối.
#[derive(Debug, Clone, PartialEq)]
pub struct VirtualCursor {
    pub x: f64,
    pub y: f64,
    pub screen: (u32, u32),
    pub entry: Side,
}

impl VirtualCursor {
    pub fn enter(entry: Side, y_ratio: f32, screen: (u32, u32)) -> Self {
        let (w, h) = (screen.0 as f64, screen.1 as f64);
        let x = match entry {
            Side::Left => 0.0,
            Side::Right => (w - 1.0).max(0.0),
        };
        let y = (y_ratio.clamp(0.0, 1.0) as f64 * (h - 1.0)).round();
        Self { x, y, screen, entry }
    }

    pub fn apply(&mut self, dx: i32, dy: i32) -> CursorStep {
        let (w, h) = (self.screen.0 as f64, self.screen.1 as f64);
        let nx = self.x + dx as f64;
        let ny = (self.y + dy as f64).clamp(0.0, (h - 1.0).max(0.0));
        let leaving = match self.entry {
            Side::Left => nx < 0.0,
            Side::Right => nx > w - 1.0,
        };
        if leaving {
            return CursorStep::Leave(ratio(ny, h));
        }
        self.x = nx.clamp(0.0, (w - 1.0).max(0.0));
        self.y = ny;
        CursorStep::Move(self.x, self.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (u32, u32) = (1920, 1080);

    #[test]
    fn edge_needs_resistance() {
        let mut d = EdgeDetector::new(3);
        let t = Instant::now();
        assert_eq!(d.feed(Side::Right, 1919.0, 539.5, SCREEN, t), None);
        assert_eq!(d.feed(Side::Right, 1919.0, 539.5, SCREEN, t), None);
        let r = d.feed(Side::Right, 1919.0, 539.5, SCREEN, t).unwrap();
        assert!((r - 0.5).abs() < 0.01);
    }

    #[test]
    fn leaving_edge_resets() {
        let mut d = EdgeDetector::new(2);
        let t = Instant::now();
        assert_eq!(d.feed(Side::Left, 0.0, 10.0, SCREEN, t), None);
        assert_eq!(d.feed(Side::Left, 50.0, 10.0, SCREEN, t), None);
        assert_eq!(d.feed(Side::Left, 0.0, 10.0, SCREEN, t), None);
        assert!(d.feed(Side::Left, 0.0, 0.0, SCREEN, t).is_some());
    }

    #[test]
    fn wrong_edge_ignored() {
        let mut d = EdgeDetector::new(1);
        let t = Instant::now();
        assert_eq!(d.feed(Side::Right, 0.0, 10.0, SCREEN, t), None);
        assert_eq!(d.feed(Side::Left, 1919.0, 10.0, SCREEN, t), None);
    }

    #[test]
    fn cooldown_blocks_then_expires() {
        let mut d = EdgeDetector::new(1);
        let t = Instant::now();
        d.cooldown(t);
        assert_eq!(d.feed(Side::Right, 1919.0, 0.0, SCREEN, t + Duration::from_millis(100)), None);
        assert!(d.feed(Side::Right, 1919.0, 0.0, SCREEN, t + SWITCH_COOLDOWN + Duration::from_millis(1)).is_some());
    }

    #[test]
    fn virtual_cursor_moves_and_returns() {
        let mut c = VirtualCursor::enter(Side::Left, 0.5, (1280, 800));
        assert_eq!((c.x, c.y), (0.0, 400.0));
        assert_eq!(c.apply(100, -50), CursorStep::Move(100.0, 350.0));
        assert_eq!(c.apply(5000, 5000), CursorStep::Move(1279.0, 799.0), "kẹp trong màn hình");
        assert_eq!(c.apply(-1279, -799), CursorStep::Move(0.0, 0.0));
        match c.apply(-1, 0) {
            CursorStep::Leave(r) => assert_eq!(r, 0.0),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn virtual_cursor_right_entry() {
        let mut c = VirtualCursor::enter(Side::Right, 1.0, (1280, 800));
        assert_eq!((c.x, c.y), (1279.0, 799.0));
        assert!(matches!(c.apply(-10, 0), CursorStep::Move(..)));
        assert!(matches!(c.apply(11, 0), CursorStep::Leave(_)));
    }

    #[test]
    fn return_position_is_inside_screen() {
        assert_eq!(return_position(Side::Right, 0.5, SCREEN), (1917.0, 540.0));
        assert_eq!(return_position(Side::Left, 0.0, SCREEN), (2.0, 0.0));
        assert_eq!(center(SCREEN), (960.0, 540.0));
    }
}
