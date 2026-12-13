#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use anyhow::Result;
use clap::Parser;
use magicinput_vn::clipboard::SystemClipboard;
use magicinput_vn::config::Config;
use magicinput_vn::engine::{self, Command, EngineOptions};
use magicinput_vn::input::{self, SystemInjector};
use magicinput_vn::protocol::Os;

/// MagicInput VN — dùng chung bàn phím, chuột và clipboard qua mạng LAN. Tác giả: Hiệp Phạm.
#[derive(Parser, Debug)]
#[command(name = "magicinput-vn", version, about)]
struct Args {
    /// Chạy không giao diện (in trạng thái ra terminal).
    #[arg(long)]
    headless: bool,
    /// Đường dẫn tệp cấu hình.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Cổng TCP để lắng nghe.
    #[arg(long)]
    port: Option<u16>,
    /// Hiện mã ghép nối ngay khi khởi động.
    #[arg(long)]
    pair: bool,
    /// Ghép nối với máy khác: địa chỉ IP (kèm --code).
    #[arg(long, requires = "code")]
    connect: Option<String>,
    /// Mã ghép nối 6 số đang hiện trên máy kia.
    #[arg(long)]
    code: Option<String>,
}

fn main() -> Result<()> {
    // Bản phát hành Windows không có cửa sổ console riêng; dùng console của dòng lệnh đã mở nó (nếu có).
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let args = Args::parse();

    let config_path = args.config.unwrap_or_else(Config::default_path);
    let mut config = Config::load_or_create(&config_path)?;
    if let Some(port) = args.port {
        config.listen_port = port;
    }

    let rt = tokio::runtime::Runtime::new()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let remote = Arc::new(AtomicBool::new(false));
    input::start_capture(tx, remote.clone());

    let handle = rt.block_on(engine::start(EngineOptions {
        config,
        config_path: Some(config_path),
        injector: Arc::new(SystemInjector::new()),
        clipboard: Arc::new(SystemClipboard::new()),
        capture: rx,
        remote_flag: remote,
        os: Os::current(),
        can_control: input::CAN_SUPPRESS,
        enable_discovery: true,
        bind_ip: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
    }))?;

    if args.pair {
        handle.send(Command::StartPairing);
    }
    if let (Some(addr), Some(code)) = (args.connect, args.code) {
        handle.send(Command::PairWith { addr, code });
    }

    if args.headless {
        let mut last = String::new();
        loop {
            let st = handle.snapshot();
            let line = format!(
                "{} | {} | mã: {}",
                st.connection.label(),
                st.control.label(),
                st.pairing_code.as_deref().unwrap_or("-")
            );
            if line != last {
                println!("{line}");
                last = line;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    magicinput_vn::gui::run(handle.clone())?;
    rt.block_on(async {
        let _ = tokio::time::timeout(Duration::from_secs(2), handle.shutdown()).await;
    });
    rt.shutdown_timeout(Duration::from_secs(1));
    Ok(())
}
