# Outlook Desktop

Ứng dụng desktop đa nền tảng (**macOS Apple Silicon** và **Windows x64**) viết bằng Rust với **GPUI** và **gpui-kit 1.1.0**, hỗ trợ quản lý, kiểm tra, tìm kiếm, trả lời thư và nhận thông báo cho hàng loạt hộp thư Outlook / Hotmail / Microsoft 365 sử dụng public OAuth2 client của Mozilla Thunderbird (`9e5f94bc-e8a4-4e73-b8be-63364c29d753`).

## Tải bản phát hành (Releases)

Chọn [Windows x64 v0.5.0](https://github.com/thuongtin/outlook-desktop/releases/tag/v0.5.0) hoặc [macOS Apple Silicon v0.4.0](https://github.com/thuongtin/outlook-desktop/releases/tag/v0.4.0). Đợt cập nhật v0.5.0 chỉ dành cho Windows.

- **macOS (Apple Silicon arm64)** dùng [Outlook-Desktop-v0.4.0-macos-arm64.dmg](https://github.com/thuongtin/outlook-desktop/releases/download/v0.4.0/Outlook-Desktop-v0.4.0-macos-arm64.dmg) đã ký mã và công chứng Apple. Mở tệp `.dmg` và kéo **Outlook Desktop.app** vào thư mục **Applications**.
- **Windows (x64)** dùng [Outlook-Desktop-v0.5.0-windows-x64.zip](https://github.com/thuongtin/outlook-desktop/releases/download/v0.5.0/Outlook-Desktop-v0.5.0-windows-x64.zip). Giải nén toàn bộ vào một thư mục cố định và chạy `outlook-desktop.exe`. Giữ `outlook-mcp.exe` nằm cùng thư mục.
  - **Trước khi nâng cấp**, thoát ứng dụng và các công cụ đang dùng MCP. Sao lưu `mailbox.db`, các tệp phụ `-wal`, `-shm`, `-journal` nếu có và `vault.dpapi` trong `%LOCALAPPDATA%\OutlookDesktop` vào thư mục riêng được bảo vệ. Nếu dùng `--db`, sao lưu tệp đã chọn cùng các tệp phụ và giữ khóa tại vị trí mặc định.
  - Bản Windows chưa ký mã nên SmartScreen có thể cảnh báo. Hãy kiểm tra nguồn tải và mã SHA-256 trước khi chạy.
  - **Thông báo trên Windows**: Ứng dụng dùng WinRT Toast với AppUserModelID `ThuongTin.OutlookDesktop`. Khi chạy tệp `.exe` rời chưa cài đặt, Windows có thể không hiển thị toast cho đến khi tạo lối tắt (shortcut) trong Start Menu có gắn AppUserModelID `ThuongTin.OutlookDesktop` (xem hướng dẫn chi tiết trong tệp `README.txt` đi kèm gói `.zip` hoặc mục Thông báo hệ thống bên dưới).
- Đối chiếu mã SHA-256 bằng tệp `SHA256SUMS.txt` của đúng bản phát hành [Windows](https://github.com/thuongtin/outlook-desktop/releases/download/v0.5.0/SHA256SUMS.txt) hoặc [macOS](https://github.com/thuongtin/outlook-desktop/releases/download/v0.4.0/SHA256SUMS.txt).
  ```bash
  # macOS / Linux
  shasum -a 256 --ignore-missing -c SHA256SUMS.txt

  # Windows PowerShell
  Get-FileHash .\Outlook-Desktop-v0.5.0-windows-x64.zip -Algorithm SHA256
  ```

### Điểm mới trên Windows v0.5.0

Trong Mailbox, cuộn gần cuối thư mục hoặc bấm **Load older** để đọc tiếp thư đã lưu rồi tải lịch sử Graph hoặc IMAP. **Ctrl+Shift+F** tìm thư trong tài khoản đang đọc. **F6** chuyển tới danh sách kết quả và **Enter** mở thư. **Ctrl+Shift+R** mở nháp trả lời cả ở cửa sổ hẹp.

Phần nghiên cứu [Rattle và AnTT](crates/outlook-core/pagination/) kiểm tra hợp đồng của tám hàm phân trang. Phạm vi chứng minh không bao gồm bước chuyển sang Rust, giao diện, mạng, SQLite hoặc tệp thực thi.

## Ảnh chụp màn hình

| Quản lý tài khoản (nhóm cần xử lý và nhóm đang ổn) | Nhập danh sách tài khoản |
| --- | --- |
| ![Accounts](docs/screenshots/01-accounts.png) | ![Import](docs/screenshots/02-import-dialog.png) |

| Hộp thư & Đọc thư + Tự nhận diện OTP | Tìm kiếm cục bộ FTS5 & Máy chủ |
| --- | --- |
| ![Mailbox](docs/screenshots/03-mailbox.png) | ![Search](docs/screenshots/04-search.png) |

| Bảng lệnh nhanh (Cmd+K / Ctrl+K) | Tìm thư trực tiếp từ bảng lệnh |
| --- | --- |
| ![Command Palette](docs/screenshots/06-command-palette.png) | ![Palette Mail Search](docs/screenshots/07-palette-mail-search.png) |

| Gợi ý tự động & Toán tử tìm kiếm | Cài đặt chu kỳ, số luồng & thông báo |
| --- | --- |
| ![Search Autocomplete](docs/screenshots/08-search-autocomplete.png) | ![Settings](docs/screenshots/05-settings.png) |

| Soạn quy tắc báo Telegram (AND / OR / NOT) |
| --- |
| ![Rules](docs/screenshots/09-rules.png) |

## Tính năng chính

- **Quản lý hàng chục nghìn tài khoản mượt mà**: danh sách ảo hóa tách nhóm cần xử lý và nhóm đang ổn, hỗ trợ chọn nhiều dòng bằng chuột hoặc bàn phím, menu **Sort**, menu ngữ cảnh chuột phải, xác nhận trước khi xóa, thao tác hàng loạt (Check / Sign Out / Delete) và 7 trạng thái đăng nhập (`Not logged in`, `Logging in`, `OK`, `Token expired`, `Locked / Verify`, `Rate limited`, `Error`).
- **Nhập danh sách linh hoạt (có token và chưa có token)**:
  - Hỗ trợ định dạng có sẵn refresh token (`email|password|refresh_token|client_id|alias` và các biến thể 4, 3, 2 cột) cùng thư mục nạp đè token đã xoay vòng `tokens/<email>.json`.
  - Hỗ trợ định dạng chưa có token (`email`, `email|password`, `email:password`): nạp ở trạng thái `Not logged in`, sau đó bấm **Sign in** (trình duyệt hệ thống với PKCE S256 qua loopback `127.0.0.1:<port>`) hoặc **Device** (Device Code Flow).
  - Mặc định **bỏ qua tài khoản đã tồn tại** để bảo vệ refresh token đã xoay vòng và **loại bỏ mật khẩu ngay khi nhập** (chỉ lưu mật khẩu mã hóa khi người dùng chủ động bật tùy chọn).
- **Hỗ trợ song song Microsoft Graph và IMAP XOAUTH2**:
  - Tự nhận diện giao thức từ `scope` / JWT `aud` sau khi refresh; mặc định dùng Microsoft Graph cho tài khoản đăng nhập mới, hoặc chuyển sang IMAP XOAUTH2 (`outlook.office365.com:993`, TLS) trong phần Cài đặt.
  - Không gửi tham số `scope` khi gọi `grant_type=refresh_token` để tránh lỗi `invalid_grant` / `AADSTS70000`, đồng thời khóa refresh theo từng tài khoản và lưu nguyên tử token mới.
- **Hộp thư chuẩn native và nhận diện OTP đa ngôn ngữ**:
  - Bộ chọn tài khoản có ô tìm kiếm nhanh (hỗ trợ Unified Inbox và danh sách 10.000+ tài khoản), chuyển đổi thư mục đầy đủ (`Inbox`, `Junk Email`, `Sent Items`, ...).
  - Tải MIME theo nhu cầu (giới hạn 20 MiB), lọc sạch HTML nguy hiểm (`<script>`, `<iframe>`, `<form>`, `javascript:`, event handler), chặn ảnh từ xa mặc định và tự động nhận diện mã OTP đa ngôn ngữ (tiếng Anh, Việt, Nhật, Tây Ban Nha, Bồ Đào Nha, Pháp, Đức, Ý) kèm nút **Copy Code**.
- **Tìm kiếm cực nhanh & gợi ý tự động (Autocomplete)**:
  - Tìm kiếm tức thì khi gõ bằng **SQLite FTS5** (nhúng sẵn qua `rusqlite` với feature `bundled`), hỗ trợ bỏ dấu tiếng Việt, giữ nút **Search Local (FTS5)** và **Search Server Now**.
  - Hỗ trợ đầy đủ 10 toán tử truy vấn: `from:`, `to:`, `subject:`, `has:attachment`, `is:unread`, `has:otp`, `account:`, `folder:`, `before:`, `after:`.
  - Gợi ý tự động người gửi/người nhận qua bảng chỉ mục `contact_index` (tối ưu cho >100.000 thư), lưu lịch sử tìm kiếm gần đây kèm nút xóa nhanh, điều hướng bằng `↑`/`↓` và `Tab`.
- **Trả lời, bôi chọn và sao chép thư**:
  - Bấm **Reply** hoặc **Reply all** ngay trong khung đọc. Nháp được giữ lại khi đóng khung trả lời. Tài khoản chưa có quyền gửi cần đăng nhập lại một lần.
  - Bôi chọn được tiêu đề, người gửi, người nhận, nội dung và header; nút **Copy all** sao chép cả phần đang xem.
- **Rule báo qua Telegram**: tạo cây điều kiện AND, OR, NOT để được báo khi có thư quan trọng, bằng bot Telegram của chính bạn (xem [hướng dẫn](#rule-và-thông-báo-qua-telegram)).
- **MCP cho ứng dụng AI** (mặc định tắt): cho ứng dụng AI đọc thư, và nếu bạn cho phép thì soạn hoặc gửi trả lời (xem [hướng dẫn](#mcp-cho-ứng-dụng-ai)).
- **Bảng lệnh nhanh (`Cmd+K` / `Ctrl+K`)**:
  - Mở nhanh từ mọi màn hình để chuyển tài khoản (tìm mờ fuzzy qua hơn 10.000 tài khoản), chuyển thư mục, chuyển màn hình, chạy thao tác nhanh (**Check All Now**, **Check Current Account**, **Import List**, **Add / Sign In**), hoặc gõ `/` để tìm thư trực tiếp kèm autocomplete.
- **Thông báo hệ thống cho thư mới và mã OTP**:
  - Tùy chỉnh trong **Settings > Notifications**: bật/tắt thông báo, chỉ nhận OTP và thư bảo mật, bật/tắt âm thanh và nút **Send Test Notification**.
  - Tối đa 3 thông báo riêng cho mỗi lượt quét; trên 3 thư đủ điều kiện sẽ gộp thành 1 thông báo tổng hợp. Thông báo chỉ hiển thị mã OTP, số hộp thư và tên miền người gửi, không lộ mật khẩu hay nội dung thư.
  - Trên macOS: dùng bản `.app` đã ký và cho phép ứng dụng trong **System Settings > Notifications**.
  - Trên Windows: dùng WinRT Toast với AppUserModelID `ThuongTin.OutlookDesktop` (cần lối tắt Start Menu đăng ký cùng ID để đảm bảo hệ điều hành hiển thị toast; tham khảo [tài liệu Microsoft về AppUserModelID](https://learn.microsoft.com/en-us/windows/win32/shell/enable-desktop-toast-with-appusermodelid)).
- **Kiểm tra định kỳ và giới hạn số luồng đồng thời**:
  - Cấu hình chu kỳ tự kiểm tra (Tắt, 1, 2, 5, 10, 15, 30, 60 phút), tự giữ phiên token sống mỗi 24 giờ và giới hạn toàn cục số luồng mạng chạy song song (`1` đến `64`, mặc định `8`), thay đổi nóng không cần khởi động lại.
  - Backoff lũy thừa theo từng tài khoản, tôn trọng `Retry-After` khi bị giới hạn 429.
- **Bảo mật dữ liệu tại chỗ**:
  - **macOS**: Master DEK 256-bit lưu trong **macOS Keychain** (`com.thuongtin.outlook-desktop` / `vault-master-dek`, không đồng bộ iCloud); cơ sở dữ liệu tại `~/Library/Application Support/OutlookDesktop/mailbox.db` (quyền `0600`).
  - **Windows**: Master DEK 256-bit bảo vệ bằng **Windows DPAPI** (`CryptProtectData` tại `%LOCALAPPDATA%\OutlookDesktop\vault.dpapi`); cơ sở dữ liệu tại `%LOCALAPPDATA%\OutlookDesktop\mailbox.db`.
  - Toàn bộ refresh token, access token và mật khẩu (nếu chọn lưu) đều được mã hóa **AES-256-GCM** với AAD riêng theo từng email. Không ghi log dữ liệu nhạy cảm; chức năng xuất CSV luôn ẩn toàn bộ bí mật.

## Phím tắt (Keyboard Shortcuts)

| Phím tắt (macOS) | Phím tắt (Windows / Linux) | Phạm vi | Chức năng |
| --- | --- | --- | --- |
| `Cmd+Q` | (không gán) | Mọi màn hình | Thoát ứng dụng (cũng có trong menu **Outlook Desktop**). Thư đang soạn được lưu; nút đỏ chỉ đóng cửa sổ, không thoát ứng dụng |
| `Cmd+K` | `Ctrl+K` | Mọi màn hình | Mở / đóng Bảng lệnh nhanh |
| `Cmd+F` | `Ctrl+F` | Mọi màn hình | Trỏ nhanh vào ô lọc / ô tìm kiếm |
| `Cmd+R` | `Ctrl+R` | Mọi màn hình | Kiểm tra hộp thư hiện tại (hoặc tất cả tài khoản đủ điều kiện) |
| `Cmd+Shift+R` | `Ctrl+Shift+R` | Mailbox | Mở khung trả lời thư đang đọc |
| `Cmd+Shift+C` | `Ctrl+Shift+C` | Mailbox | Sao chép toàn bộ nội dung thư đang mở |
| `Cmd+A`, `Cmd+C` | `Ctrl+A`, `Ctrl+C` | Nội dung thư | Chọn hết và sao chép vùng đang bôi (sau khi bấm vào nội dung) |
| `↑` / `↓`, `Shift+↑` / `Shift+↓` | `↑` / `↓`, `Shift+↑` / `Shift+↓` | Accounts | Chọn tài khoản / chọn nhiều tài khoản liền nhau |
| `Cmd+A` | `Ctrl+A` | Accounts | Chọn tất cả tài khoản |
| `Enter`, `Cmd+Enter` | `Enter`, `Ctrl+Enter` | Accounts | Chạy thao tác chính / mở hộp thư của tài khoản |
| `Esc` | `Esc` | Mọi popup | Đóng lớp phủ trên cùng |
| `↑` / `↓` | `↑` / `↓` | Bảng lệnh / Gợi ý tìm kiếm | Di chuyển lên / xuống giữa các kết quả |
| `Enter` | `Enter` | Bảng lệnh / Gợi ý tìm kiếm | Thực thi mục đang chọn hoặc chạy tìm kiếm |
| `Tab` | `Tab` | Gợi ý tìm kiếm / Chế độ Search Mail | Chấp nhận toán tử, địa chỉ, thư mục hoặc lịch sử đang chọn |
| `/` | `/` | Bảng lệnh nhanh (ký tự đầu) | Chuyển thẳng sang chế độ tìm kiếm thư kèm autocomplete |

## Rule và thông báo qua Telegram

Bot do bạn tự tạo; ứng dụng chỉ gửi tin khi đang chạy.

1. Trong Telegram, mở **@BotFather**, gõ `/newbot`, đặt tên rồi chép token.
2. Mở bot vừa tạo và bấm **Start**. Muốn báo vào nhóm thì thêm bot vào nhóm và gửi `/start` trong nhóm.
3. Lấy chat ID: mở `https://api.telegram.org/bot<token>/getUpdates` bằng trình duyệt, tìm `"chat":{"id": ...}` (ID nhóm bắt đầu bằng dấu `-`). Không chia sẻ URL này vì nó chứa token.
4. Vào **Settings > Telegram alerts**, dán token và chat ID, bấm **Save**, bấm **Send test message**, rồi bật **Send rule alerts to Telegram**.
5. Ở tab **Rules**, tạo rule mới hoặc thêm một mẫu có sẵn (**Case opened**, **Buyer message**, **Sale**), bấm **Test** để thử trên thư đã lưu, rồi bật rule.

- Rule xét tiêu đề, người gửi, tên miền người gửi, người nhận và nội dung thư, ghép **ALL** (AND), **ANY** (OR) và **NOT** lồng nhiều cấp. Mẫu chỉ là điểm bắt đầu vì mỗi sàn có thể đổi câu chữ.
- Rule xét thư vào Inbox và Junk nhận sau lúc bật. Thử rule không gửi gì.
- Mỗi tin gồm tên rule, tài khoản nhận, người gửi, tiêu đề, giờ nhận và mặc định kèm trích đoạn tối đa 300 ký tự. Telegram lưu lại nội dung đó. Mã xác minh nhận dạng được sẽ bị che; tắt **Include an excerpt** nếu không muốn gửi nội dung thư.
- **History** liệt kê tin đang chờ, đã gửi, lỗi và không rõ. Với tin không rõ, kiểm tra khung chat trước khi bấm **Send again**.

## MCP cho ứng dụng AI

Ứng dụng AI hỗ trợ MCP (stdio) có thể đọc hộp thư qua chương trình `outlook-mcp` đi kèm. Không có cổng mạng nào được mở, và Outlook Desktop phải đang chạy.

1. Mở **Settings**, ở thẻ **MCP** chọn mức quyền: **Off** (mặc định), **Read only**, **Read and draft**, hoặc **Read, draft and send**.
2. Bấm **Copy client config** rồi tự dán vào cấu hình của ứng dụng AI. Nếu chuyển thư mục cài đặt thì chép lại cấu hình.

| Tool | Chức năng |
| --- | --- |
| `list_accounts` | Liệt kê tài khoản và trạng thái |
| `search_messages` | Tìm thư đã lưu trên máy |
| `read_message` | Đọc nội dung thư dạng văn bản |
| `list_rules` | Liệt kê các rule đã cấu hình |
| `create_reply_draft` | Tạo nháp trả lời trong ứng dụng, chưa gửi |
| `send_reply` | Gửi nháp do MCP tạo (tối đa 10 lần mỗi giờ) |

> **Cảnh báo**: thư có thể chứa mã OTP, link đặt lại mật khẩu, hoặc câu lệnh nhằm điều khiển AI. Ứng dụng AI đọc được có thể gửi nội dung đó cho nhà cung cấp mô hình. Chỉ bật khi bạn tin ứng dụng AI đó, và chỉ bật mức gửi khi chấp nhận rủi ro. Ứng dụng AI không đặt được người nhận: người nhận lấy từ thư gốc.

## Biên dịch từ mã nguồn

### Yêu cầu môi trường

- Rust toolchain (`rustup`, Rust 1.89+, edition `2024`)
- **macOS**: macOS 14+ (Apple Silicon `arm64`)
- **Windows**: Windows 10/11 x64 với MSVC Build Tools (Visual Studio C++ workload) và Windows SDK (chứa `fxc.exe` để biên dịch shader D3D11 cho bản release)
- Để đóng gói kèm MCP: Node.js 22.13+ và Bun 1.3.9 (đặt biến `BUN` nếu dùng bản cài ở chỗ khác)

### Kiểm tra và chạy thử

```bash
# Kiểm tra định dạng mã nguồn
cargo fmt --all -- --check

# Kiểm tra clippy nghiêm ngặt
cargo clippy --workspace --all-targets -- -D warnings

# Chạy toàn bộ unit test và property test
cargo test --workspace

# Chạy ứng dụng
cargo run --release --bin outlook-desktop
```

Các cờ dòng lệnh dùng cho thử nghiệm cô lập (không chạm Keychain/DPAPI hay dữ liệu thật):

```bash
cargo run --bin outlook-desktop -- --test-vault --demo-seed --tab accounts
cargo run --bin outlook-desktop -- --db /tmp/test-outlook.db --test-vault
```

### Đóng gói phát hành

- **macOS** (truyền chứng chỉ qua biến môi trường `SIGN_IDENTITY`):
  ```bash
  SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" ./scripts/package-macos.sh
  ```
- **Windows** (PowerShell trên Windows):
  ```powershell
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package-windows.ps1
  ```

## Kiến trúc mã nguồn

Xem chi tiết thiết kế tại [docs/DESIGN.md](docs/DESIGN.md).

- `crates/outlook-core`: mô hình dữ liệu, bộ phân tích import, máy trạng thái đăng nhập 7 trạng thái, tìm kiếm truy vấn/fuzzy, nhận diện OTP đa ngôn ngữ, `SecretString` tự xóa bộ nhớ.
- `crates/outlook-store`: lưu trữ SQLite + FTS5 qua `rusqlite` (`bundled`), chỉ mục `contact_index`, mã hóa AES-256-GCM gắn macOS Keychain / Windows DPAPI.
- `crates/outlook-auth`: OAuth2 Thunderbird (refresh không scope, loopback PKCE S256, Device Code Flow, phân loại `AADSTS`).
- `crates/outlook-mail`: tầng giao thức kép Microsoft Graph và IMAP XOAUTH2, giải mã MIME và lọc HTML an toàn.
- `crates/outlook-scheduler`: bộ giới hạn luồng đồng thời động, khóa chống trùng theo tài khoản, lịch kiểm tra định kỳ và backoff.
- `crates/outlook-notify`: gửi thông báo của rule qua Telegram.
- `crates/outlook-ipc`: kênh nội bộ giữa ứng dụng và chương trình MCP.
- `mcp`: chương trình MCP `outlook-mcp` (TypeScript, đóng gói bằng Bun).
- `vendor/gpui-base`: `gpui-base` 1.1.0 (Apache 2.0) kèm một bản vá, xem [PATCHES.md](vendor/gpui-base/PATCHES.md).
- `crates/outlook-app`: giao diện native GPUI + `gpui-kit 1.1.0`, bảng lệnh nhanh, gợi ý tìm kiếm và thông báo hệ thống.

## Giấy phép

Phát hành theo giấy phép [MIT](LICENSE). Riêng `vendor/gpui-base` theo giấy phép [Apache 2.0](vendor/gpui-base/LICENSE-APACHE).
