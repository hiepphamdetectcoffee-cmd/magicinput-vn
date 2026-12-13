# MagicInput VN

**Một bàn phím, một chuột cho hai máy tính trong cùng mạng LAN.**
Di chuột qua mép màn hình là con trỏ sang máy kia; gõ phím, cuộn chuột và dán clipboard như dùng chung một máy.

Tác giả: **Hiệp Phạm** · Giấy phép MIT · macOS, Windows (Linux: chỉ làm máy được điều khiển)

## Tính năng

- Chia sẻ bàn phím, chuột và nút cuộn giữa hai máy (macOS ↔ Windows, macOS ↔ macOS, Windows ↔ Windows).
- Đồng bộ clipboard văn bản (hỗ trợ tiếng Việt có dấu, tối đa 512 KB).
- Tự tìm máy trong mạng LAN; không cần tài khoản, không cần Internet.
- Ghép nối bằng mã 6 số (SPAKE2), sau đó mọi dữ liệu được mã hoá ChaCha20-Poly1305.
- Tự đổi ⌘ Command (Mac) ↔ Ctrl (Windows) để phím tắt quen tay vẫn đúng.
- "Mép cứng": phải đẩy chuột vào mép vài lần mới chuyển máy, tránh chuyển nhầm.
- Phím tắt khẩn cấp đưa con trỏ về máy này: **Ctrl + Alt + Esc** (Mac: Control + Option + Esc).
- Tự kết nối lại khi mạng chập chờn; nhả mọi phím đang giữ khi mất kết nối.

## Cài đặt

Tải bản mới nhất ở mục [Releases](https://github.com/hiepphamdetectcoffee-cmd/magicinput-vn/releases)
(hoặc mục *Artifacts* của lần chạy CI gần nhất):

| Hệ điều hành | Tệp |
|---|---|
| macOS (Apple Silicon + Intel) | `MagicInputVN-<phiên bản>-macos-universal.dmg` |
| Windows 10/11 x64 | `MagicInputVN-<phiên bản>-windows-x64-setup.exe` (hoặc bản `portable.zip`) |
| Linux x64 | `MagicInputVN-<phiên bản>-linux-x64.tar.gz` |

**macOS:** kéo *MagicInput VN* vào Applications. Ứng dụng chưa được Apple công chứng, nên lần đầu hãy
nhấp chuột phải → *Mở*. Sau đó vào *Cài đặt hệ thống → Quyền riêng tư & Bảo mật* và bật MagicInput VN trong
**Trợ năng (Accessibility)** và **Giám sát nhập liệu (Input Monitoring)**, rồi mở lại ứng dụng.

**Windows:** chạy trình cài đặt; chọn "Mở tường lửa" để hai máy thấy nhau (TCP 47820, UDP 47821).

## Sử dụng

1. Mở MagicInput VN trên cả hai máy (cùng mạng Wi-Fi/LAN).
2. Máy thứ nhất: bấm **Hiện mã ghép nối trên máy này**.
3. Máy thứ hai: chọn máy thứ nhất trong danh sách (hoặc nhập địa chỉ IP), nhập mã 6 số rồi bấm **Ghép nối**.
4. Chọn máy kia nằm **bên trái** hay **bên phải**, rồi đẩy chuột qua mép đó.

Hai máy chỉ cần ghép nối một lần; lần sau tự kết nối. Bấm **Huỷ ghép nối** để quên máy kia.

### Dòng lệnh

```
magicinput-vn                      # mở giao diện
magicinput-vn --pair               # mở và hiện mã ghép nối ngay
magicinput-vn --headless --connect 192.168.1.20 --code 123456
magicinput-vn --help
```

## Bảo mật

- Mã ghép nối chỉ dùng được một lần và hết hạn sau 5 phút. Đoán sai mã không làm lộ thông tin (SPAKE2).
- Sau khi ghép nối, hai máy giữ một bí mật chung 32 byte trong tệp cấu hình (quyền 0600) và dùng nó để xác thực
  lẫn nhau mỗi lần kết nối; mỗi phiên có khoá riêng, chống phát lại và sửa gói tin.
- Chỉ hoạt động trong mạng LAN; không có máy chủ trung gian.

## Tự build

Cần [Rust](https://rustup.rs) bản ổn định mới nhất.

```
cargo test
cargo run --release
```

Linux cần thêm: `sudo apt install libx11-dev libxtst-dev libxi-dev libxkbcommon-dev libwayland-dev libgl1-mesa-dev libxdo-dev`.

Đóng gói: `packaging/macos/make-dmg.sh` (macOS) và `packaging/windows/installer.iss` (Inno Setup 6).
Workflow [CI](.github/workflows/ci.yml) chạy kiểm thử trên Linux/macOS/Windows và tạo `.dmg`, trình cài đặt Windows
cho mỗi lần đẩy code; đẩy tag `v*` để tạo bản phát hành.

## Ghi công

Ý tưởng lấy cảm hứng từ [Magicinput](https://github.com/betoxf/Magicinput). MagicInput VN được viết lại hoàn toàn
từ đầu bằng Rust, không dùng mã nguồn của dự án đó.

Phông chữ [Be Vietnam Pro](https://github.com/bettergui/BeVietnamPro) (SIL Open Font License, xem `assets/fonts/OFL.txt`).
Bản dịch tiếng Việt cho trình cài đặt Inno Setup do memecoder thực hiện.

© 2026 Hiệp Phạm
