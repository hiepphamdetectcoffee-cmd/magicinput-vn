//! Bộ điều phối: kết nối, ghép nối, chuyển quyền điều khiển và đồng bộ clipboard.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::clipboard::{ClipboardIo, ClipboardSync};
use crate::config::{Config, PeerConfig};
use crate::crypto::{self, Secret};
use crate::discovery::{self, Beacon, Discovered};
use crate::input::{Captured, Injector};
use crate::keymap::{self, HotkeyTracker, Pressed};
use crate::layout::{self, CursorStep, EdgeDetector, VirtualCursor};
use crate::net::{self, Incoming, LocalIdentity, PairOutcome, SecureConn};
use crate::protocol::{Message, Os, Side};

pub const PAIRING_CODE_TTL: Duration = Duration::from_secs(300);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const PING_INTERVAL: Duration = Duration::from_secs(2);
const PEER_TIMEOUT: Duration = Duration::from_secs(8);
const DISCOVERY_TTL: Duration = Duration::from_secs(10);
const MAX_LOG: usize = 30;
const MAX_PENDING_HANDSHAKES: usize = 8;
/// Một nấc lăn chuột trên Windows/Linux tương đương bao nhiêu pixel cuộn trên Mac.
const WHEEL_PX_PER_NOTCH: i64 = 30;

#[derive(Debug, Clone)]
pub enum Command {
    StartPairing,
    CancelPairing,
    /// Ghép nối với máy đang hiển thị mã. `addr` là "ip" hoặc "ip:cổng".
    PairWith {
        addr: String,
        code: String,
    },
    SetSide(Side),
    SetCmdAsCtrl(bool),
    SetClipboardSync(bool),
    SetEdgeResistance(u32),
    SetDeviceName(String),
    Forget,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnState {
    #[default]
    NotPaired,
    Offline,
    Connected,
}

impl ConnState {
    pub fn label(self) -> &'static str {
        match self {
            ConnState::NotPaired => "Chưa ghép nối",
            ConnState::Offline => "Ngoại tuyến",
            ConnState::Connected => "Đã kết nối",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ControlState {
    #[default]
    Local,
    /// Máy này đang điều khiển máy kia.
    Controlling,
    /// Máy kia đang điều khiển máy này.
    Controlled,
}

impl ControlState {
    pub fn label(self) -> &'static str {
        match self {
            ControlState::Local => "Đang dùng máy này",
            ControlState::Controlling => "Đang điều khiển máy kia",
            ControlState::Controlled => "Máy kia đang điều khiển máy này",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PeerStatus {
    pub id: String,
    pub name: String,
    pub os: Os,
    pub side: Side,
    pub addr: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredStatus {
    pub id: String,
    pub name: String,
    pub os: Os,
    pub addr: String,
}

/// Ảnh chụp trạng thái cho giao diện.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub device_id: String,
    pub device_name: String,
    pub os: Os,
    pub listen_port: u16,
    pub pairing_code: Option<String>,
    pub pairing_busy: bool,
    pub discovered: Vec<DiscoveredStatus>,
    pub peer: Option<PeerStatus>,
    pub connection: ConnState,
    pub control: ControlState,
    pub can_control: bool,
    pub cmd_as_ctrl: bool,
    pub sync_clipboard: bool,
    pub edge_resistance: u32,
    pub log: Vec<String>,
}

pub struct EngineOptions {
    pub config: Config,
    pub config_path: Option<PathBuf>,
    pub injector: Arc<dyn Injector>,
    pub clipboard: Arc<dyn ClipboardIo>,
    pub capture: UnboundedReceiver<Captured>,
    /// Bật khi đang điều khiển máy kia (luồng bắt sự kiện sẽ chặn phím/chuột cục bộ).
    pub remote_flag: Arc<AtomicBool>,
    pub os: Os,
    pub can_control: bool,
    pub enable_discovery: bool,
    pub bind_ip: IpAddr,
}

#[derive(Clone)]
pub struct EngineHandle {
    pub commands: UnboundedSender<Command>,
    pub status: Arc<Mutex<Status>>,
    stopped: watch::Receiver<bool>,
}

impl EngineHandle {
    pub fn send(&self, cmd: Command) {
        let _ = self.commands.send(cmd);
    }

    /// Dừng bộ điều phối và chờ nó nhả hết phím/chuột đang giữ.
    pub async fn shutdown(&self) {
        self.send(Command::Shutdown);
        let _ = self.stopped.clone().wait_for(|s| *s).await;
    }

    pub fn snapshot(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
}

#[derive(Default)]
struct Shared {
    pairing_code: Option<(String, Instant)>,
    peer: Option<(String, Secret)>,
}

enum Event {
    Accepted(Incoming, SocketAddr),
    AcceptFailed(String),
    Dialed(Result<SecureConn>, SocketAddr),
    PairResult(Result<PairOutcome>, SocketAddr),
    ConnMsg(u64, Message),
    ConnClosed(u64, String),
    Discovered(Discovered),
}

struct Conn {
    id: u64,
    dialed_by_me: bool,
    tx: UnboundedSender<Message>,
    reader: JoinHandle<()>,
    writer: JoinHandle<()>,
    last_rx: Instant,
    last_ping: Instant,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.reader.abort();
        self.writer.abort();
    }
}

enum Role {
    Local,
    Controlling { center: (f64, f64), pressed: Pressed },
    Controlled { cursor: VirtualCursor, pressed: Pressed },
}

/// Khởi động bộ điều phối trên runtime tokio hiện tại.
pub async fn start(opts: EngineOptions) -> Result<EngineHandle> {
    let listener = TcpListener::bind(SocketAddr::new(opts.bind_ip, opts.config.listen_port))
        .await
        .with_context(|| format!("không mở được cổng TCP {}", opts.config.listen_port))?;
    let port = listener.local_addr()?.port();
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    let status = Arc::new(Mutex::new(Status::default()));
    let (stopped_tx, stopped_rx) = watch::channel(false);
    let ident = LocalIdentity {
        device_id: opts.config.device_id.clone(),
        name: opts.config.device_name.clone(),
        os: opts.os,
        listen_port: port,
    };
    let shared = Arc::new(Mutex::new(Shared { pairing_code: None, peer: opts.config.peer_secret() }));

    tokio::spawn(accept_loop(listener, ident.clone(), shared.clone(), ev_tx.clone()));

    if opts.enable_discovery {
        let (dtx, mut drx) = mpsc::unbounded_channel();
        let beacon = Beacon::new(&ident.device_id, &ident.name, port, ident.os);
        tokio::spawn(discovery::run(beacon, opts.config.discovery_port, dtx));
        let ev = ev_tx.clone();
        tokio::spawn(async move {
            while let Some(d) = drx.recv().await {
                if ev.send(Event::Discovered(d)).is_err() {
                    break;
                }
            }
        });
    }

    let edge = EdgeDetector::new(opts.config.edge_resistance);
    let mut actor = Actor {
        cfg: opts.config,
        cfg_path: opts.config_path,
        ident,
        port,
        injector: opts.injector,
        clipboard: opts.clipboard,
        remote_flag: opts.remote_flag,
        can_control: opts.can_control,
        status: status.clone(),
        shared,
        ev_tx,
        conn: None,
        next_conn_id: 1,
        peer_os: None,
        dialing: false,
        last_dial: None,
        offline_since: Instant::now(),
        role: Role::Local,
        edge,
        hotkey: HotkeyTracker::default(),
        clip: ClipboardSync::default(),
        discovered: HashMap::new(),
        pair_in_progress: false,
        log: Vec::new(),
        wheel_acc: (0, 0),
        local_buttons: HashSet::new(),
        stopped: stopped_tx,
    };
    actor.log("Đã khởi động MagicInput VN");
    actor.publish();
    tokio::spawn(actor.run(cmd_rx, ev_rx, opts.capture));
    Ok(EngineHandle { commands: cmd_tx, status, stopped: stopped_rx })
}

async fn accept_loop(
    listener: TcpListener,
    ident: LocalIdentity,
    shared: Arc<Mutex<Shared>>,
    ev: UnboundedSender<Event>,
) {
    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_PENDING_HANDSHAKES));
    loop {
        let (stream, addr) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!("accept lỗi: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            tracing::debug!("bỏ kết nối từ {addr}: quá nhiều lượt bắt tay đang chờ");
            continue;
        };
        let ident = ident.clone();
        let shared = shared.clone();
        let ev = ev.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let s1 = shared.clone();
            let take_code = move || {
                let mut g = s1.lock().unwrap();
                match g.pairing_code.take() {
                    Some((code, at)) if at.elapsed() < PAIRING_CODE_TTL => Some(code),
                    _ => None,
                }
            };
            let secret_for = move |id: &str| {
                let g = shared.lock().unwrap();
                g.peer.as_ref().filter(|(pid, _)| pid == id).map(|(_, s)| *s)
            };
            let res = tokio::time::timeout(HANDSHAKE_TIMEOUT, net::accept(stream, &ident, take_code, secret_for)).await;
            let _ = match res {
                Ok(Ok(inc)) => ev.send(Event::Accepted(inc, addr)),
                Ok(Err(e)) => ev.send(Event::AcceptFailed(format!("{addr}: {e:#}"))),
                Err(_) => ev.send(Event::AcceptFailed(format!("{addr}: quá thời gian bắt tay"))),
            };
        });
    }
}

fn parse_addr(input: &str, default_port: u16) -> Result<SocketAddr> {
    let s = input.trim();
    if s.is_empty() {
        bail!("chưa nhập địa chỉ");
    }
    if let Ok(a) = s.parse::<SocketAddr>() {
        return Ok(a);
    }
    if let Ok(ip) = s.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, default_port));
    }
    use std::net::ToSocketAddrs;
    let with_port = if s.contains(':') { s.to_string() } else { format!("{s}:{default_port}") };
    with_port.to_socket_addrs().ok().and_then(|mut it| it.next()).ok_or_else(|| anyhow!("địa chỉ không hợp lệ: {s}"))
}

struct Actor {
    cfg: Config,
    cfg_path: Option<PathBuf>,
    ident: LocalIdentity,
    port: u16,
    injector: Arc<dyn Injector>,
    clipboard: Arc<dyn ClipboardIo>,
    remote_flag: Arc<AtomicBool>,
    can_control: bool,
    status: Arc<Mutex<Status>>,
    shared: Arc<Mutex<Shared>>,
    ev_tx: UnboundedSender<Event>,
    conn: Option<Conn>,
    next_conn_id: u64,
    peer_os: Option<Os>,
    dialing: bool,
    last_dial: Option<Instant>,
    offline_since: Instant,
    role: Role,
    edge: EdgeDetector,
    hotkey: HotkeyTracker,
    clip: ClipboardSync,
    discovered: HashMap<String, (Discovered, Instant)>,
    pair_in_progress: bool,
    log: Vec<String>,
    wheel_acc: (i64, i64),
    local_buttons: HashSet<rdev::Button>,
    stopped: watch::Sender<bool>,
}

impl Actor {
    async fn run(
        mut self,
        mut cmd_rx: UnboundedReceiver<Command>,
        mut ev_rx: UnboundedReceiver<Event>,
        mut capture: UnboundedReceiver<Captured>,
    ) {
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        let mut capture_open = true;
        loop {
            tokio::select! {
                cmd = cmd_rx.recv() => {
                    match cmd {
                        Some(Command::Shutdown) | None => break,
                        Some(c) => self.on_command(c),
                    }
                    self.publish();
                }
                Some(ev) = ev_rx.recv() => {
                    self.on_event(ev);
                    self.publish();
                }
                c = capture.recv(), if capture_open => {
                    match c {
                        Some(c) => {
                            let before = self.control_state();
                            self.on_capture(c);
                            if before != self.control_state() {
                                self.publish();
                            }
                        }
                        None => capture_open = false,
                    }
                }
                _ = tick.tick() => {
                    self.on_tick();
                    self.publish();
                }
            }
        }
        self.leave_local();
        self.remote_flag.store(false, Ordering::SeqCst);
        let _ = self.stopped.send(true);
    }

    fn log(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::info!("{msg}");
        self.log.push(msg);
        if self.log.len() > MAX_LOG {
            self.log.remove(0);
        }
    }

    fn save(&mut self) {
        if let Some(p) = &self.cfg_path
            && let Err(e) = self.cfg.save(p)
        {
            self.log(format!("Không lưu được cấu hình: {e:#}"));
        }
        self.shared.lock().unwrap().peer = self.cfg.peer_secret();
    }

    fn control_state(&self) -> ControlState {
        match self.role {
            Role::Local => ControlState::Local,
            Role::Controlling { .. } => ControlState::Controlling,
            Role::Controlled { .. } => ControlState::Controlled,
        }
    }

    fn publish(&self) {
        let code = self
            .shared
            .lock()
            .unwrap()
            .pairing_code
            .as_ref()
            .filter(|(_, at)| at.elapsed() < PAIRING_CODE_TTL)
            .map(|(c, _)| c.clone());
        let mut discovered: Vec<DiscoveredStatus> = self
            .discovered
            .values()
            .map(|(d, _)| DiscoveredStatus {
                id: d.id.clone(),
                name: d.name.clone(),
                os: d.os,
                addr: d.addr.to_string(),
            })
            .collect();
        discovered.sort_by(|a, b| a.name.cmp(&b.name));
        let s = Status {
            device_id: self.cfg.device_id.clone(),
            device_name: self.cfg.device_name.clone(),
            os: self.ident.os,
            listen_port: self.port,
            pairing_code: code,
            pairing_busy: self.pair_in_progress,
            discovered,
            peer: self.cfg.peer.as_ref().map(|p| PeerStatus {
                id: p.id.clone(),
                name: p.name.clone(),
                os: p.os,
                side: p.side,
                addr: p.addr.clone(),
            }),
            connection: if self.cfg.peer.is_none() {
                ConnState::NotPaired
            } else if self.conn.is_some() {
                ConnState::Connected
            } else {
                ConnState::Offline
            },
            control: self.control_state(),
            can_control: self.can_control,
            cmd_as_ctrl: self.cfg.cmd_as_ctrl,
            sync_clipboard: self.cfg.sync_clipboard,
            edge_resistance: self.cfg.edge_resistance,
            log: self.log.clone(),
        };
        *self.status.lock().unwrap() = s;
    }

    fn send(&self, msg: Message) {
        if let Some(c) = &self.conn {
            let _ = c.tx.send(msg);
        }
    }

    // ----- lệnh từ giao diện -----

    fn on_command(&mut self, cmd: Command) {
        match cmd {
            Command::StartPairing => {
                let code = crypto::generate_pairing_code();
                self.shared.lock().unwrap().pairing_code = Some((code.clone(), Instant::now()));
                self.log("Đã tạo mã ghép nối (hết hạn sau 5 phút, dùng được một lần)");
            }
            Command::CancelPairing => {
                self.shared.lock().unwrap().pairing_code = None;
            }
            Command::PairWith { addr, code } => self.pair_with(&addr, &code),
            Command::SetSide(side) => {
                if let Some(p) = &mut self.cfg.peer {
                    p.side = side;
                    self.save();
                    self.send(Message::Layout { peer_side: side });
                    self.log(match side {
                        Side::Left => "Máy kia nằm bên trái",
                        Side::Right => "Máy kia nằm bên phải",
                    });
                }
            }
            Command::SetCmdAsCtrl(v) => {
                self.cfg.cmd_as_ctrl = v;
                self.save();
            }
            Command::SetClipboardSync(v) => {
                self.cfg.sync_clipboard = v;
                self.save();
            }
            Command::SetEdgeResistance(v) => {
                self.cfg.edge_resistance = v.clamp(1, 20);
                self.edge.resistance = self.cfg.edge_resistance;
                self.save();
            }
            Command::SetDeviceName(name) => {
                let name = name.trim().to_string();
                if !name.is_empty() {
                    self.cfg.device_name = name.clone();
                    self.ident.name = name;
                    self.save();
                }
            }
            Command::Forget => {
                if let Some(p) = self.cfg.peer.take() {
                    self.drop_conn("đã quên thiết bị");
                    self.peer_os = None;
                    self.save();
                    self.log(format!("Đã quên {}", p.name));
                }
            }
            Command::Shutdown => {}
        }
    }

    fn pair_with(&mut self, addr: &str, code: &str) {
        let Some(code) = crypto::normalize_code(code) else {
            self.log("Mã ghép nối phải gồm 6 chữ số");
            return;
        };
        let addr = match parse_addr(addr, crate::DEFAULT_TCP_PORT) {
            Ok(a) => a,
            Err(e) => {
                self.log(format!("{e}"));
                return;
            }
        };
        if self.pair_in_progress {
            return;
        }
        self.pair_in_progress = true;
        self.log(format!("Đang ghép nối với {addr}…"));
        let ident = self.ident.clone();
        let ev = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = async {
                let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr))
                    .await
                    .map_err(|_| anyhow!("không kết nối được {addr}"))?
                    .with_context(|| format!("không kết nối được {addr}"))?;
                tokio::time::timeout(HANDSHAKE_TIMEOUT, net::client_pair(stream, &ident, &code))
                    .await
                    .map_err(|_| anyhow!("quá thời gian ghép nối"))?
            }
            .await;
            let _ = ev.send(Event::PairResult(res, addr));
        });
    }

    fn store_peer(&mut self, out: PairOutcome, addr: Option<SocketAddr>, side: Side) {
        self.drop_conn("ghép nối thiết bị mới");
        self.cfg.peer = Some(PeerConfig {
            id: out.peer_id,
            name: out.peer_name.clone(),
            os: out.peer_os,
            secret: hex::encode(out.secret),
            addr: addr.map(|a| a.to_string()),
            side,
        });
        self.peer_os = Some(out.peer_os);
        self.save();
        self.last_dial = None;
        self.log(format!("Đã ghép nối với {} ({})", out.peer_name, out.peer_os.label()));
    }

    // ----- sự kiện mạng -----

    fn on_event(&mut self, ev: Event) {
        match ev {
            Event::Accepted(Incoming::Paired(out), addr) => {
                let port = out.peer_port;
                // Máy hiển thị mã mặc định coi máy kia ở bên trái; máy nhập mã coi ở bên phải.
                self.store_peer(out, Some(SocketAddr::new(addr.ip(), port)), Side::Left);
            }
            Event::Accepted(Incoming::Session(conn), _addr) => self.install_conn(conn, false),
            Event::AcceptFailed(e) => self.log(format!("Từ chối kết nối {e}")),
            Event::PairResult(res, addr) => {
                self.pair_in_progress = false;
                match res {
                    Ok(out) => self.store_peer(out, Some(addr), Side::Right),
                    Err(e) => self.log(format!("Ghép nối thất bại: {e:#}")),
                }
            }
            Event::Dialed(res, addr) => {
                self.dialing = false;
                match res {
                    Ok(conn) => {
                        if let Some(p) = &mut self.cfg.peer
                            && p.addr.as_deref() != Some(&addr.to_string())
                        {
                            p.addr = Some(addr.to_string());
                            self.save();
                        }
                        self.install_conn(conn, true)
                    }
                    Err(e) => tracing::debug!("kết nối {addr} lỗi: {e:#}"),
                }
            }
            Event::ConnMsg(id, msg) => {
                if self.conn.as_ref().is_some_and(|c| c.id == id) {
                    if let Some(c) = &mut self.conn {
                        c.last_rx = Instant::now();
                    }
                    self.on_message(msg);
                }
            }
            Event::ConnClosed(id, why) => {
                if self.conn.as_ref().is_some_and(|c| c.id == id) {
                    self.drop_conn(&why);
                }
            }
            Event::Discovered(d) => {
                self.discovered.insert(d.id.clone(), (d, Instant::now()));
            }
        }
    }

    fn install_conn(&mut self, conn: SecureConn, dialed_by_me: bool) {
        if self.cfg.peer.as_ref().map(|p| &p.id) != Some(&conn.peer_id) {
            return;
        }
        if let Some(existing) = &self.conn {
            // Hai máy cùng gọi nhau: giữ kết nối do máy có mã nhỏ hơn khởi tạo.
            let me_lower = self.cfg.device_id < conn.peer_id;
            let new_preferred = dialed_by_me == me_lower;
            let old_preferred = existing.dialed_by_me == me_lower;
            if old_preferred && !new_preferred {
                return;
            }
            self.drop_conn("thay bằng kết nối mới");
        }
        let id = self.next_conn_id;
        self.next_conn_id += 1;
        let SecureConn { mut reader, mut writer, .. } = conn;
        let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
        let ev = self.ev_tx.clone();
        let writer_task = tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                if writer.send(&m).await.is_err() {
                    break;
                }
            }
        });
        let reader_task = tokio::spawn(async move {
            loop {
                match reader.recv().await {
                    Ok(m) => {
                        if ev.send(Event::ConnMsg(id, m)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = ev.send(Event::ConnClosed(id, format!("{e:#}")));
                        break;
                    }
                }
            }
        });
        let now = Instant::now();
        self.conn =
            Some(Conn { id, dialed_by_me, tx, reader: reader_task, writer: writer_task, last_rx: now, last_ping: now });
        self.send(Message::Hello {
            name: self.cfg.device_name.clone(),
            os: self.ident.os,
            screen: self.injector.screen_size(),
            version: crate::VERSION.into(),
        });
        // Bố cục có thể đã đổi khi mất kết nối: máy có mã nhỏ hơn quyết định để hai bên luôn khớp.
        if let Some(p) = &self.cfg.peer
            && self.cfg.device_id < p.id
        {
            self.send(Message::Layout { peer_side: p.side });
        }
        let name = self.cfg.peer.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        self.log(format!("Đã kết nối với {name}"));
    }

    fn drop_conn(&mut self, why: &str) {
        if self.conn.take().is_some() {
            self.leave_local();
            self.offline_since = Instant::now();
            self.log(format!("Mất kết nối ({why})"));
        }
    }

    fn on_tick(&mut self) {
        let now = Instant::now();
        {
            let mut g = self.shared.lock().unwrap();
            if g.pairing_code.as_ref().is_some_and(|(_, at)| at.elapsed() >= PAIRING_CODE_TTL) {
                g.pairing_code = None;
            }
        }
        self.discovered.retain(|_, (_, seen)| seen.elapsed() < DISCOVERY_TTL);

        if let Some(c) = &mut self.conn {
            if now.duration_since(c.last_rx) > PEER_TIMEOUT {
                self.drop_conn("máy kia không phản hồi");
            } else if now.duration_since(c.last_ping) >= PING_INTERVAL {
                c.last_ping = now;
                let _ = c.tx.send(Message::Ping);
            }
            return;
        }

        let Some(peer) = self.cfg.peer.clone() else { return };
        let Some(secret) = peer.secret_bytes() else { return };
        if self.dialing {
            return;
        }
        // Máy có mã nhỏ hơn gọi trước; máy kia chờ thêm để tránh hai kết nối song song.
        let me_lower = self.cfg.device_id < peer.id;
        let interval = if me_lower { Duration::from_secs(2) } else { Duration::from_secs(6) };
        if self.last_dial.is_some_and(|t| now.duration_since(t) < interval)
            || (!me_lower && now.duration_since(self.offline_since) < interval)
        {
            return;
        }
        let addr = self
            .discovered
            .get(&peer.id)
            .map(|(d, _)| d.addr)
            .or_else(|| peer.addr.as_deref().and_then(|a| a.parse().ok()));
        let Some(addr) = addr else { return };
        self.dialing = true;
        self.last_dial = Some(now);
        let ident = self.ident.clone();
        let ev = self.ev_tx.clone();
        tokio::spawn(async move {
            let res = async {
                let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr))
                    .await
                    .map_err(|_| anyhow!("quá thời gian kết nối"))??;
                tokio::time::timeout(HANDSHAKE_TIMEOUT, net::client_session(stream, &ident, &peer.id, &secret))
                    .await
                    .map_err(|_| anyhow!("quá thời gian bắt tay"))?
            }
            .await;
            let _ = ev.send(Event::Dialed(res, addr));
        });
    }

    // ----- thông điệp từ máy kia -----

    fn on_message(&mut self, msg: Message) {
        match msg {
            Message::Hello { name, os, .. } => {
                self.peer_os = Some(os);
                if let Some(p) = &mut self.cfg.peer
                    && (p.name != name || p.os != os)
                {
                    p.name = name;
                    p.os = os;
                    self.save();
                }
            }
            Message::Ping => self.send(Message::Pong),
            Message::Pong => {}
            Message::Layout { peer_side } => {
                if let Some(p) = &mut self.cfg.peer {
                    p.side = peer_side.opposite();
                    self.save();
                }
            }
            Message::Clipboard { text } => {
                if self.cfg.sync_clipboard {
                    self.clip.incoming(&text);
                    self.clipboard.set_text(&text);
                }
            }
            Message::Enter { entry, y_ratio } => {
                if matches!(self.role, Role::Controlling { .. }) {
                    // Cả hai cùng đẩy qua mép: nhường cho máy kia.
                    self.leave_local();
                }
                let screen = self.injector.screen_size();
                let cursor = VirtualCursor::enter(entry, y_ratio, screen);
                self.injector.move_to(cursor.x, cursor.y);
                // Nút nhấn trên máy này sẽ được nhả khi đang bị điều khiển, không theo dõi được nữa.
                self.local_buttons.clear();
                self.role = Role::Controlled { cursor, pressed: Pressed::default() };
                self.edge.cooldown(Instant::now());
            }
            Message::MouseDelta { dx, dy } => {
                let step = match &mut self.role {
                    Role::Controlled { cursor, .. } => cursor.apply(dx, dy),
                    _ => return,
                };
                match step {
                    CursorStep::Move(x, y) => self.injector.move_to(x, y),
                    CursorStep::Leave(y_ratio) => {
                        self.release_injected();
                        if self.cfg.sync_clipboard
                            && let Some(text) = self.clip.outgoing(self.clipboard.get_text())
                        {
                            self.send(Message::Clipboard { text });
                        }
                        self.send(Message::Leave { y_ratio });
                        self.role = Role::Local;
                        self.edge.cooldown(Instant::now());
                    }
                }
            }
            Message::MouseButton { button, down } => {
                if let Role::Controlled { pressed, .. } = &mut self.role {
                    pressed.button(button, down);
                    self.injector.button(button, down);
                }
            }
            Message::Wheel { dx, dy } => {
                if matches!(self.role, Role::Controlled { .. }) {
                    if self.ident.os == Os::MacOs {
                        self.injector.wheel(dx, dy);
                    } else {
                        let acc = &mut self.wheel_acc;
                        acc.0 += dx;
                        acc.1 += dy;
                        let (nx, ny) = (acc.0 / WHEEL_PX_PER_NOTCH, acc.1 / WHEEL_PX_PER_NOTCH);
                        acc.0 -= nx * WHEEL_PX_PER_NOTCH;
                        acc.1 -= ny * WHEEL_PX_PER_NOTCH;
                        if nx != 0 || ny != 0 {
                            self.injector.wheel(nx, ny);
                        }
                    }
                }
            }
            Message::Key { key, down } => {
                if let Role::Controlled { pressed, .. } = &mut self.role {
                    pressed.key(key, down);
                    self.injector.key(key, down);
                }
            }
            Message::ReleaseAll => {
                if matches!(self.role, Role::Controlled { .. }) {
                    self.release_injected();
                    self.role = Role::Local;
                    self.edge.cooldown(Instant::now());
                }
            }
            Message::Leave { y_ratio } => {
                if matches!(self.role, Role::Controlling { .. }) {
                    let side = self.peer_side();
                    let screen = self.injector.screen_size();
                    self.end_controlling();
                    let (x, y) = layout::return_position(side, y_ratio, screen);
                    self.injector.move_to(x, y);
                }
            }
        }
    }

    fn release_injected(&mut self) {
        if let Role::Controlled { pressed, .. } = &mut self.role {
            let (keys, buttons) = pressed.take();
            for k in keys {
                self.injector.key(k, false);
            }
            for b in buttons {
                self.injector.button(b, false);
            }
        }
    }

    fn peer_side(&self) -> Side {
        self.cfg.peer.as_ref().map(|p| p.side).unwrap_or_default()
    }

    // ----- sự kiện bàn phím/chuột cục bộ -----

    fn on_capture(&mut self, c: Captured) {
        match &mut self.role {
            Role::Local => {
                let (x, y) = match c {
                    Captured::MouseMove { x, y } => (x, y),
                    Captured::Button { button, down } => {
                        if down {
                            self.local_buttons.insert(button);
                        } else {
                            self.local_buttons.remove(&button);
                        }
                        return;
                    }
                    _ => return,
                };
                // Không chuyển máy khi đang giữ nút chuột (ví dụ đang kéo cửa sổ).
                if !self.local_buttons.is_empty() || !self.can_control || self.conn.is_none() || self.cfg.peer.is_none()
                {
                    return;
                }
                let screen = self.injector.screen_size();
                if let Some(y_ratio) = self.edge.feed(self.peer_side(), x, y, screen, Instant::now()) {
                    self.start_controlling(y_ratio);
                }
            }
            Role::Controlling { center, pressed } => {
                let peer_os = self.peer_os.or(self.cfg.peer.as_ref().map(|p| p.os)).unwrap_or_default();
                match c {
                    Captured::MouseMove { x, y } => {
                        let dx = (x - center.0).round() as i32;
                        let dy = (y - center.1).round() as i32;
                        if dx == 0 && dy == 0 {
                            return;
                        }
                        let (cx, cy) = *center;
                        self.send(Message::MouseDelta { dx, dy });
                        self.injector.move_to(cx, cy);
                    }
                    Captured::Button { button, down } => {
                        if !down && !pressed.buttons.contains(&button) {
                            return;
                        }
                        pressed.button(button, down);
                        self.send(Message::MouseButton { button, down });
                    }
                    Captured::Wheel { dx, dy } => {
                        let k = if self.ident.os == Os::MacOs { 1 } else { WHEEL_PX_PER_NOTCH };
                        self.send(Message::Wheel { dx: dx * k, dy: dy * k });
                    }
                    Captured::Key { key, down } => {
                        if self.hotkey.update(key, down) {
                            self.send(Message::ReleaseAll);
                            self.end_controlling();
                            let (cx, cy) = layout::center(self.injector.screen_size());
                            self.injector.move_to(cx, cy);
                            self.log("Đã đưa con trỏ về máy này (phím tắt)");
                            return;
                        }
                        // Phím đã nhấn trước khi chuyển máy được nhả ngay trên máy này.
                        if !down && !pressed.keys.contains(&key) {
                            return;
                        }
                        pressed.key(key, down);
                        if let Some(k) = keymap::translate(key, self.ident.os, peer_os, self.cfg.cmd_as_ctrl) {
                            self.send(Message::Key { key: k, down });
                        }
                    }
                }
            }
            Role::Controlled { .. } => {}
        }
    }

    fn start_controlling(&mut self, y_ratio: f32) {
        if self.cfg.sync_clipboard
            && let Some(text) = self.clip.outgoing(self.clipboard.get_text())
        {
            self.send(Message::Clipboard { text });
        }
        self.send(Message::Enter { entry: self.peer_side().opposite(), y_ratio });
        let center = layout::center(self.injector.screen_size());
        self.remote_flag.store(true, Ordering::SeqCst);
        self.injector.move_to(center.0, center.1);
        self.hotkey.reset();
        self.role = Role::Controlling { center, pressed: Pressed::default() };
    }

    fn end_controlling(&mut self) {
        self.remote_flag.store(false, Ordering::SeqCst);
        self.hotkey.reset();
        self.role = Role::Local;
        self.edge.cooldown(Instant::now());
    }

    /// Thu hồi mọi quyền điều khiển khi mất kết nối.
    fn leave_local(&mut self) {
        match self.role {
            Role::Controlling { .. } => {
                self.end_controlling();
                let (cx, cy) = layout::center(self.injector.screen_size());
                self.injector.move_to(cx, cy);
            }
            Role::Controlled { .. } => {
                self.release_injected();
                self.role = Role::Local;
            }
            Role::Local => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_addresses() {
        assert_eq!(parse_addr("192.168.1.5", 47820).unwrap(), "192.168.1.5:47820".parse().unwrap());
        assert_eq!(parse_addr(" 10.0.0.2:5000 ", 47820).unwrap(), "10.0.0.2:5000".parse().unwrap());
        assert!(parse_addr("", 47820).is_err());
    }
}
