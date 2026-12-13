//! Hai engine thật nói chuyện qua loopback: ghép nối, chuyển điều khiển, gửi phím, clipboard.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use magicinput_vn::clipboard::{ClipboardIo, MemoryClipboard};
use magicinput_vn::config::Config;
use magicinput_vn::engine::{self, Command, ConnState, ControlState, EngineHandle, EngineOptions, Status};
use magicinput_vn::input::{Captured, Injected, RecordingInjector};
use magicinput_vn::protocol::{Os, Side};
use rdev::Key;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

struct Node {
    handle: EngineHandle,
    capture: UnboundedSender<Captured>,
    injector: Arc<RecordingInjector>,
    clipboard: Arc<MemoryClipboard>,
    remote: Arc<AtomicBool>,
}

async fn node(name: &str, port: u16, os: Os, can_control: bool, clip: Option<&str>) -> Node {
    let config = Config { device_name: name.into(), listen_port: port, ..Config::default() };
    let injector = Arc::new(RecordingInjector::new((1920, 1080)));
    let clipboard = Arc::new(MemoryClipboard(Mutex::new(clip.map(String::from))));
    let remote = Arc::new(AtomicBool::new(false));
    let (tx, rx) = unbounded_channel();
    let handle = engine::start(EngineOptions {
        config,
        config_path: None,
        injector: injector.clone(),
        clipboard: clipboard.clone(),
        capture: rx,
        remote_flag: remote.clone(),
        os,
        can_control,
        enable_discovery: false,
        bind_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
    })
    .await
    .expect("khởi động engine");
    Node { handle, capture: tx, injector, clipboard, remote }
}

async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..200 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("hết thời gian chờ: {what}");
}

fn st(n: &Node) -> Status {
    n.handle.snapshot()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pair_switch_type_and_return() {
    let a = node("Máy A", 0, Os::MacOs, true, Some("Xin chào Việt Nam")).await;
    let b = node("Máy B", 0, Os::Windows, false, None).await;

    a.handle.send(Command::StartPairing);
    wait_for("mã ghép nối", || st(&a).pairing_code.is_some()).await;
    let code = st(&a).pairing_code.unwrap();
    b.handle.send(Command::PairWith { addr: format!("127.0.0.1:{}", st(&a).listen_port), code });

    for _ in 0..200 {
        if st(&a).connection == ConnState::Connected && st(&b).connection == ConnState::Connected {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        (st(&a).connection, st(&b).connection),
        (ConnState::Connected, ConnState::Connected),
        "log A: {:?}\nlog B: {:?}",
        st(&a).log,
        st(&b).log
    );
    assert_eq!(st(&a).peer.unwrap().name, "Máy B");
    assert_eq!(st(&b).peer.unwrap().name, "Máy A");

    // B nằm bên phải A; phía B phải tự hiểu A ở bên trái.
    a.handle.send(Command::SetSide(Side::Right));
    wait_for("B nhận bố cục", || st(&b).peer.map(|p| p.side) == Some(Side::Left)).await;

    // Đẩy chuột vào mép phải ba lần (độ cứng mặc định = 3).
    for _ in 0..3 {
        a.capture.send(Captured::MouseMove { x: 1919.0, y: 540.0 }).unwrap();
    }
    wait_for("A điều khiển B", || {
        st(&a).control == ControlState::Controlling && st(&b).control == ControlState::Controlled
    })
    .await;
    assert!(a.remote.load(Ordering::SeqCst), "A phải chặn sự kiện cục bộ");
    wait_for("clipboard sang B", || b.clipboard.get_text().as_deref() == Some("Xin chào Việt Nam")).await;

    // Cmd+C trên Mac phải thành Ctrl+C trên Windows.
    for (key, down) in [(Key::MetaLeft, true), (Key::KeyC, true), (Key::KeyC, false), (Key::MetaLeft, false)] {
        a.capture.send(Captured::Key { key, down }).unwrap();
    }
    wait_for("B nhận Ctrl+C", || {
        let ev = b.injector.events();
        ev.contains(&Injected::Key(Key::ControlLeft, true)) && ev.contains(&Injected::Key(Key::KeyC, false))
    })
    .await;
    assert!(!b.injector.events().contains(&Injected::Key(Key::MetaLeft, true)));

    // Di chuột tương đối trên B.
    let before = b.injector.events().len();
    a.capture.send(Captured::MouseMove { x: 960.0 + 30.0, y: 540.0 + 10.0 }).unwrap();
    wait_for("B di chuột", || b.injector.events()[before..].iter().any(|e| matches!(e, Injected::MoveTo(..)))).await;

    // Phím tắt Ctrl+Alt+Esc đưa con trỏ về A.
    for key in [Key::ControlLeft, Key::Alt, Key::Escape] {
        a.capture.send(Captured::Key { key, down: true }).unwrap();
    }
    wait_for("về lại A", || st(&a).control == ControlState::Local && st(&b).control == ControlState::Local).await;
    assert!(!a.remote.load(Ordering::SeqCst));

    // B không còn giữ phím nào sau khi trả quyền điều khiển.
    let ev = b.injector.events();
    for key in [Key::ControlLeft, Key::Alt] {
        let downs = ev.iter().filter(|e| **e == Injected::Key(key, true)).count();
        let ups = ev.iter().filter(|e| **e == Injected::Key(key, false)).count();
        assert!(ups >= downs, "{key:?} vẫn bị giữ trên B");
    }

    a.handle.send(Command::Shutdown);
    b.handle.send(Command::Shutdown);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_code_does_not_pair() {
    let a = node("A", 0, Os::Linux, true, None).await;
    let b = node("B", 0, Os::Linux, true, None).await;
    a.handle.send(Command::StartPairing);
    wait_for("mã", || st(&a).pairing_code.is_some()).await;
    let code = st(&a).pairing_code.unwrap();
    let wrong = if code == "000000" { "111111".to_string() } else { "000000".to_string() };
    b.handle.send(Command::PairWith { addr: format!("127.0.0.1:{}", st(&a).listen_port), code: wrong });
    wait_for("B thử xong", || !st(&b).pairing_busy && !st(&b).log.is_empty() && st(&b).log.len() >= 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(st(&a).peer.is_none());
    assert!(st(&b).peer.is_none());
    assert_eq!(st(&b).connection, ConnState::NotPaired);
}
