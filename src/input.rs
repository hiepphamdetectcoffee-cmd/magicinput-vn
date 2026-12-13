//! Bắt và giả lập bàn phím/chuột (qua thư viện rdev).

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::sync::atomic::Ordering;

use rdev::{Button, EventType, Key};
use tokio::sync::mpsc::UnboundedSender;

/// macOS và Windows chặn được phím/chuột khi đang điều khiển máy kia. Linux (X11) chỉ nghe được,
/// nên Linux hiện chỉ đóng vai máy được điều khiển.
pub const CAN_SUPPRESS: bool = cfg!(any(target_os = "macos", target_os = "windows"));

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Captured {
    MouseMove { x: f64, y: f64 },
    Button { button: Button, down: bool },
    Wheel { dx: i64, dy: i64 },
    Key { key: Key, down: bool },
}

impl Captured {
    pub fn from_event(e: &EventType) -> Captured {
        match *e {
            EventType::MouseMove { x, y } => Captured::MouseMove { x, y },
            EventType::ButtonPress(b) => Captured::Button { button: b, down: true },
            EventType::ButtonRelease(b) => Captured::Button { button: b, down: false },
            EventType::Wheel { delta_x, delta_y } => Captured::Wheel { dx: delta_x, dy: delta_y },
            EventType::KeyPress(k) => Captured::Key { key: k, down: true },
            EventType::KeyRelease(k) => Captured::Key { key: k, down: false },
        }
    }
}

/// Bắt đầu nghe bàn phím/chuột trên một luồng riêng. Khi `remote` bật, sự kiện bị chặn
/// trên máy này và chỉ được chuyển sang máy kia.
pub fn start_capture(tx: UnboundedSender<Captured>, remote: Arc<AtomicBool>) {
    std::thread::Builder::new()
        .name("mivn-capture".into())
        .spawn(move || run_capture(tx, remote))
        .expect("tạo luồng bắt sự kiện");
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn run_capture(tx: UnboundedSender<Captured>, remote: Arc<AtomicBool>) {
    let held = Mutex::new((std::collections::HashSet::new(), std::collections::HashSet::new()));
    let res = rdev::grab(move |event| {
        let _ = tx.send(Captured::from_event(&event.event_type));
        let mut held = held.lock().unwrap();
        let (held_keys, held_buttons) = &mut *held;
        let pass = match event.event_type {
            // Không chặn di chuyển chuột (bộ điều phối tự đưa con trỏ về giữa màn hình),
            // trừ khi nút chuột nhấn trên máy này còn giữ, để không kéo cửa sổ cục bộ theo.
            EventType::MouseMove { .. } => held_buttons.is_empty() || !remote.load(Ordering::Relaxed),
            EventType::KeyPress(k) => {
                let local = !remote.load(Ordering::Relaxed);
                if local {
                    held_keys.insert(k);
                }
                local
            }
            // Phím/nút đã nhấn trên máy này thì luôn được nhả trên máy này.
            EventType::KeyRelease(k) => held_keys.remove(&k) || !remote.load(Ordering::Relaxed),
            EventType::ButtonPress(b) => {
                let local = !remote.load(Ordering::Relaxed);
                if local {
                    held_buttons.insert(b);
                }
                local
            }
            EventType::ButtonRelease(b) => held_buttons.remove(&b) || !remote.load(Ordering::Relaxed),
            EventType::Wheel { .. } => !remote.load(Ordering::Relaxed),
        };
        if pass { Some(event) } else { None }
    });
    if let Err(e) = res {
        tracing::error!(
            "không bắt được bàn phím/chuột: {e:?}. Trên macOS hãy cấp quyền Trợ năng và Giám sát nhập liệu."
        );
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn run_capture(tx: UnboundedSender<Captured>, remote: Arc<AtomicBool>) {
    let _ = remote;
    let res = rdev::listen(move |event| {
        let _ = tx.send(Captured::from_event(&event.event_type));
    });
    if let Err(e) = res {
        tracing::error!("không nghe được bàn phím/chuột: {e:?}");
    }
}

/// Đích để phát lại sự kiện trên máy này.
pub trait Injector: Send + Sync {
    fn screen_size(&self) -> (u32, u32);
    fn move_to(&self, x: f64, y: f64);
    fn button(&self, button: Button, down: bool);
    fn wheel(&self, dx: i64, dy: i64);
    fn key(&self, key: Key, down: bool);
}

/// Phát sự kiện thật qua hệ điều hành.
pub struct SystemInjector {
    fallback: (u32, u32),
}

impl SystemInjector {
    pub fn new() -> Self {
        Self { fallback: (1920, 1080) }
    }

    fn send(&self, e: EventType) {
        if let Err(err) = rdev::simulate(&e) {
            tracing::debug!("giả lập {e:?} lỗi: {err:?}");
        }
    }
}

impl Default for SystemInjector {
    fn default() -> Self {
        Self::new()
    }
}

impl Injector for SystemInjector {
    fn screen_size(&self) -> (u32, u32) {
        match rdev::display_size() {
            Ok((w, h)) if w > 0 && h > 0 => (w as u32, h as u32),
            _ => self.fallback,
        }
    }

    fn move_to(&self, x: f64, y: f64) {
        self.send(EventType::MouseMove { x, y });
    }

    fn button(&self, button: Button, down: bool) {
        self.send(if down { EventType::ButtonPress(button) } else { EventType::ButtonRelease(button) });
    }

    fn wheel(&self, dx: i64, dy: i64) {
        self.send(EventType::Wheel { delta_x: dx, delta_y: dy });
    }

    fn key(&self, key: Key, down: bool) {
        self.send(if down { EventType::KeyPress(key) } else { EventType::KeyRelease(key) });
    }
}

/// Sự kiện đã phát (dùng cho kiểm thử và chế độ chạy thử).
#[derive(Debug, Clone, PartialEq)]
pub enum Injected {
    MoveTo(f64, f64),
    Button(Button, bool),
    Wheel(i64, i64),
    Key(Key, bool),
}

/// Ghi lại sự kiện thay vì phát thật.
pub struct RecordingInjector {
    pub screen: (u32, u32),
    pub log: Mutex<Vec<Injected>>,
}

impl RecordingInjector {
    pub fn new(screen: (u32, u32)) -> Self {
        Self { screen, log: Mutex::new(Vec::new()) }
    }

    pub fn events(&self) -> Vec<Injected> {
        self.log.lock().unwrap().clone()
    }
}

impl Injector for RecordingInjector {
    fn screen_size(&self) -> (u32, u32) {
        self.screen
    }
    fn move_to(&self, x: f64, y: f64) {
        self.log.lock().unwrap().push(Injected::MoveTo(x, y));
    }
    fn button(&self, button: Button, down: bool) {
        self.log.lock().unwrap().push(Injected::Button(button, down));
    }
    fn wheel(&self, dx: i64, dy: i64) {
        self.log.lock().unwrap().push(Injected::Wheel(dx, dy));
    }
    fn key(&self, key: Key, down: bool) {
        self.log.lock().unwrap().push(Injected::Key(key, down));
    }
}
