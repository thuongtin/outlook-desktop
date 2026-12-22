Outlook Desktop v{{VERSION}} (Windows x64)
====================================

1. Cách chạy nhanh
------------------
- Giải nén toàn bộ tệp trong gói zip vào một thư mục cố định (ví dụ: C:\Apps\OutlookDesktop).
- Nhấp đúp vào outlook-desktop.exe để khởi chạy ứng dụng.
- Giữ outlook-mcp.exe nằm cùng thư mục với outlook-desktop.exe.
- Cập nhật từ bản cũ: đóng ứng dụng (và ứng dụng AI đang dùng MCP), rồi chép đè các
  tệp mới. Dữ liệu nằm ở thư mục riêng (mục 5) nên không bị ghi đè.
- Phím tắt chính: Ctrl+K (Bảng lệnh nhanh), Ctrl+F (Tìm kiếm), Ctrl+R (Kiểm tra hộp thư).

2. Lưu ý Windows SmartScreen (bản chưa ký mã)
---------------------------------------------
Bản Windows hiện chưa được ký mã số. Khi mở lần đầu, Windows Defender SmartScreen
có thể hiển thị cảnh báo "Windows protected your PC". Để tiếp tục:
  1) Bấm "More info"
  2) Bấm "Run anyway"

3. Thông báo hệ thống (Windows Toast)
-------------------------------------
Ứng dụng dùng Windows Toast với AppUserModelID:

  ThuongTin.OutlookDesktop

Chạy trực tiếp tệp .exe rời không bảo đảm hiện được thông báo. Windows cần một lối
tắt trong Start Menu gắn đúng AppUserModelID này:
  - Tạo lối tắt trỏ tới outlook-desktop.exe tại:
      %APPDATA%\Microsoft\Windows\Start Menu\Programs\Outlook Desktop.lnk
  - Gắn thuộc tính System.AppUserModel.ID = ThuongTin.OutlookDesktop cho lối tắt đó.
  - Bật thông báo trong Windows Settings > System > Notifications, sau đó thử bằng
    nút "Send Test Notification" trong Settings > Notifications của ứng dụng.

Tài liệu của Microsoft:
https://learn.microsoft.com/en-us/windows/win32/shell/enable-desktop-toast-with-appusermodelid

4. MCP cho ứng dụng AI (mặc định tắt)
-------------------------------------
Ứng dụng AI hỗ trợ MCP (stdio) có thể đọc hộp thư, và nếu bạn cho phép thì soạn và
gửi trả lời, qua outlook-mcp.exe. Không có cổng mạng nào được mở.
  - Mở Settings, ở thẻ MCP chọn mức quyền: Off (mặc định), Read only,
    Read and draft, hoặc Read, draft and send.
  - Bấm "Copy client config" rồi tự dán vào cấu hình của ứng dụng AI. Ứng dụng này
    không sửa cấu hình của client nào.
  - Outlook Desktop phải đang chạy. Nếu chuyển thư mục cài đặt thì chép lại cấu hình.
  - Cảnh báo: thư có thể chứa mã OTP, link đặt lại mật khẩu, hoặc câu lệnh nhằm điều
    khiển AI. Ứng dụng AI đọc được có thể gửi nội dung đó cho nhà cung cấp mô hình.
    Chỉ bật khi bạn tin ứng dụng AI đó, và chỉ bật mức gửi khi chấp nhận rủi ro.

5. Dữ liệu và bảo mật
---------------------
- Cơ sở dữ liệu và khóa mã hóa (bảo vệ bằng Windows DPAPI) được lưu cục bộ tại:
    %LOCALAPPDATA%\OutlookDesktop\mailbox.db
    %LOCALAPPDATA%\OutlookDesktop\vault.dpapi
- Không chia sẻ thư mục này với người khác.

6. Tải bản cập nhật
-------------------
https://github.com/thuongtin/outlook-desktop
