# PLAN v6 — Photon: multi-application workspace

## 0. Chỉ thị bắt buộc cho AI Code Agent

Triển khai **một project Rust duy nhất**, tên workspace đề xuất `photon` (hoặc giữ tên project đích đã được người dùng chọn). Mục tiêu lâu dài gồm ba ứng dụng sản phẩm độc lập trong cùng workspace: `photon-image-viewer`, `photon-image-browser`, `photon-image-editor`. Hai nhóm library dùng chung là `photon-framework` (L1: hạ tầng sâu) và `components` (L2: các thành phần chức năng tùy chọn, có GUI hoặc không GUI). Không xây GUI Framework mới hoặc wrapper bắt buộc quanh egui. Egui/eframe là toolkit ứng dụng chọn trực tiếp. Giai đoạn này **chỉ phát triển Image Viewer thật và các phần framework nó cần**. Browser/Editor là phạm vi roadmap, không triển khai, không tạo crate rỗng, không thêm dependency của chúng vào Viewer. Không tạo ba repository, không tạo demo mini-viewer thay sản phẩm.

Nguồn tham khảo/tái sử dụng: `tienv2i/photon`. Audit mã hiện hữu, bóc tách cơ chế phù hợp, giữ Photon nguồn nguyên vẹn. Nếu chưa có workspace đích, tạo thư mục `photon-next` cạnh source checkout để tránh ghi đè; tên thư mục là đề xuất, không đổi tên workspace đã có. Một Git repository, một Cargo workspace root, một Cargo.lock và một bộ tài liệu kiến trúc. Các app là target/package riêng, có thể build/chạy/phát hành riêng. Không tạo remote, push/publish khi chưa được phép.

Triển khai code thật theo checkpoint, không dừng ở skeleton. Tái sử dụng implementation hiện có. Báo cáo bằng chứng build/test, điều khiển, screenshot thật và số đo hiệu năng. Không tuyên bố đã kiểm chứng khi chưa chạy. PLAN này thay thế v1–v5.

## 1. Kiến trúc ba tầng trong một project

```text
Photon (một repository / Cargo workspace)
│
├─ L3 Applications — composition root, nghiệp vụ, runner
│    image-viewer    [triển khai giai đoạn 1]
│    image-browser   [roadmap]
│    image-editor    [roadmap]
│       │                         │                         │
│       │ chọn hạ tầng            │ chọn component           │ chọn toolkit
│       ▼                         ▼                         ▼
├─ L1 Deep Framework        L2 Shared Components       egui/eframe (MVP GUI)
│    photon-framework        comp-image (nếu cần)        hoặc Iced/Slint/Qt
│    protocol/runtime/IPC    comp-file-browser           hoặc không GUI
│    debug/observe/...       comp-egui-capture/viewport
│                            (chỉ trích khi cần)
│    Không phụ thuộc L2/L3; L2 không phụ thuộc L3.
│    L2 ưu tiên độc lập L1; chỉ dùng primitive L1 khi có lý do thực tế.
└─ Rust / OS / dependency bên thứ ba cần thiết
```

Ba tầng là nhóm trách nhiệm, không phải chuỗi dependency bắt buộc. App có thể gọi L1, L2 và toolkit trực tiếp. L2 là tập các thư viện nhỏ, có thể là GUI component hoặc non-GUI component, không phải framework thứ hai, không có API bao bọc toàn bộ toolkit, event loop hay renderer riêng. App tự sở hữu layout, khởi tạo toolkit, window/event loop và debug bridge. L2 không biết app cụ thể. L1 không biết L2, GUI hay nghiệp vụ ảnh. Ưu tiên component độc lập L1 để dễ test và tái sử dụng; nếu có nhu cầu thật mới cho phép dependency một chiều vào primitive L1 hẹp, có giải trình và graph test. Không tạo bridge chung phụ thuộc cả GUI và runtime trong MVP. Thay toolkit chỉ thay presentation và các component đặc thù toolkit; core, headless, L1 và component thuần vẫn giữ nguyên. Không cần tạo component nếu API toolkit trực tiếp đã đủ.

### 1.1 Cấu trúc workspace đề xuất

```text
photon-next/                       # thư mục ví dụ, không phải tên binary
  Cargo.toml                       # virtual workspace, default-members hợp lý
  Cargo.lock
  AGENTS.md
  README.md
  LICENSE
  docs/
    ARCHITECTURE.md
    STATE.md
    MIGRATION.md
    CLI.md
    TEST-REPORT.md
  crates/
    framework/                    # L1: nhóm photon-framework
      fw-protocol/
      fw-runtime/
      fw-ipc/
      fw-cli/
      fw-storage/
      fw-shell/
      fw-observe/                  # nếu thực sự cần sau audit
      fw-automation/               # nếu thực sự cần sau audit
    components/                   # L2: chỉ tạo crate có consumer thực tế
      # comp-image/               # codec/metadata thuần, nếu trích từ nguồn
      # comp-file-browser/        # tái sử dụng nguồn nếu Viewer cần scan
      # comp-egui-capture/        # capture helper, nếu đáng trích
      # comp-egui-image-view/     # viewport widget, nếu đáng trích
      # comp-egui-common/         # chỉ khi có nhiều helper liên quan
    apps/                         # L3: nhiều sản phẩm độc lập
      image-viewer/               # phát triển ngay
        protocol/
        core/
        host/                     # nếu có nhu cầu chia sẻ setup
        gui/                      # binary photon-image-viewer
        headless/                 # binary photon-image-viewer-headless
        cli/                      # binary photon-image-viewerctl
      # image-browser/            # roadmap, chưa tạo crate
      # image-editor/             # roadmap, chưa tạo crate
  fixtures/
  scenarios/
  scripts/
```

Tên crate là đề xuất. Ưu tiên giữ tên/API fw-* nguồn. `photon-framework` là tên nhóm thư viện L1, có thể thêm facade crate re-export opt-in nếu hữu ích, không tạo chỉ để có tên. `viewer-host` là tùy chọn: chỉ tạo nếu cần chia sẻ setup, lifecycle/IPC giữa hai runner. Không nhân bản startup logic. Các crate protocol/core/gui/headless/cli tách package nhằm cô lập dependency Cargo, không phải các sản phẩm hay repository riêng. Các package của Viewer nằm dưới apps/image-viewer; tên package viewer-* giữ nguyên để chạy các lệnh trong plan. Có thể gộp package nếu vẫn chứng minh được mọi graph mục tiêu; không tạo crate rỗng. Ví dụ/test component độc lập (nếu có) chỉ là test fixture, không phải Browser/Editor hay sản phẩm thứ hai. Không tạo package L2 rỗng để đạt sơ đồ.

### 1.2 Dependency rules

- L1 → chỉ L1 và dependency hạ tầng chung cần thiết. Không L2/L3, không toolkit/renderer/windowing/image decoder nghiệp vụ, kể cả transitively.
- L2 → dependency đúng chức năng của từng component. Component thuần không toolkit/windowing/GUI renderer; component egui chỉ import API egui/eframe thực sự cần. Không L3, không IPC/MCP/AppCore/lifecycle service riêng. Mặc định không L1; ngoại lệ primitive L1 hẹp phải giải trình và kiểm chứng. Không dependency vòng hoặc kéo cả nhóm components.
- L3 domain/core → L1 cần thiết và L2 non-GUI cần thiết; protocol không decoder/GUI. L3 GUI runner/bridge → app core + L1 + toolkit trực tiếp + component GUI chọn lọc. Headless → app core + L1 + non-GUI component cần thiết. CLI → app protocol + transport/CLI helpers; không GUI hoặc decoder nếu không cần.
- Không crate nào tự tạo thread, runtime, socket, tracing subscriber hoặc renderer chỉ vì được import/link. Host gọi init và sở hữu lifetime.
- Không AI model nhúng, plugin loader, database, HTTP server, workflow engine lớn hoặc background service bắt buộc.
- Không đưa nghiệp vụ zoom/pan/navigation/decoder vào L1. L2 có thể cung cấp decoder, widget hiển thị texture và phép tính geometry tổng quát; không sở hữu playlist, command, state authoritative hay policy Viewer.

### 1.3 Quy tắc multi-app và khả năng mở rộng

- L1/L2 không hardcode danh tính Viewer, Browser, Editor hoặc phụ thuộc app crate; component chuyên môn như image viewport/file browser được phép có API theo chức năng. App identity do host truyền vào. Không dùng global current app hoặc một state/revision/journal chung cho toàn workspace.
- Mỗi app có protocol domain riêng. Envelope, status/error, capability và debug contract dùng chung ở L1; app command schema và MCP tool nghiệp vụ do app cung cấp. Không tạo enum tổng hợp mọi command của ba app trong framework.
- Mỗi process có runtime/lifecycle riêng khi cần. Dùng chung thư viện không đồng nghĩa với dùng chung daemon, runtime hoặc global state. Không tạo launcher trung tâm hoặc service liên ứng dụng ở giai đoạn 1.
- Định danh instance bằng app_id + profile + instance_id; tách socket, lock, config, cache, log, journal, artifact theo app/profile/instance tùy loại dữ liệu. Hai app cùng instance name không xung đột. Không hardcode `viewer` trong code hạ tầng. Test bằng hai app_id giả lập sử dụng cùng API L1, không cần tạo Browser/Editor.
- Không có dependency ngang giữa executable/host/core của các app. Khi Browser hoặc Editor cần dùng chức năng Viewer, ưu tiên mở process/IPC có contract hoặc trích logic thuần dùng chung khi nhu cầu đã rõ. Chưa triển khai orchestration liên app. Không kéo decoder, thumbnail, edit engine vào L1; chỉ đưa vào L2 nếu ranh giới tái sử dụng thực tế rõ.
- L2 chính là `crates/components/`: có thể chứa image codecs, file scanner, image metadata, cache ảnh, file browser component hoặc GUI helper. Giai đoạn 1 chỉ trích nếu nguồn đã có ranh giới hữu ích hoặc Viewer thực sự dùng và có lý do tách; không xây sẵn image suite SDK, thumbnail engine hay edit engine chỉ vì roadmap.
- Component GUI cung cấp primitive chọn lọc, không ép app có cùng layout, renderer hay toolkit. Viewer dùng egui trực tiếp; Browser và Editor sau này có thể chọn egui hoặc toolkit khác mà không sửa L1. Mỗi app sở hữu GUI debug bridge. Chỉ trích bridge dùng chung khi có consumer thực tế và không làm GUI dependency lọt vào L1 hoặc core/headless.
- Chứng minh khả năng mở rộng bằng test generic AppCore thứ hai dạng counter/test fixture (không phải sản phẩm), app_id isolation, test/example component độc lập nếu có và dependency gates. Không tuyên bố Browser/Editor đã được kiểm chứng khi chưa triển khai.

## 2. Audit nguồn và baseline

1. Ghi commit nguồn, trạng thái working tree, Rust toolchain, OS, display server, backend và cấu hình build.
2. Đọc AGENTS.md, Cargo.toml, ARCHITECTURE.md, STATE.md; kiểm tra code thực tế, không tin tài liệu cũ tuyệt đối.
3. Audit fw-protocol, fw-runtime, fw-ipc, fw-cli, fw-storage, fw-shell, fw-ui, fw-panels, fw-dialogs. Tìm screenshot, UI tree, journal/replay, log/trace, MCP, lifecycle, instance registry trong toàn repo. Kiểm tra implementation chứ không chỉ field/type.
4. Audit photon-viewer, photon-app-viewer, photon-viewer-canvas và photon-image để xác định logic hữu ích có thể chuyển sang sản phẩm đích. Không kéo manager/editor/plugins vào viewer MVP. Không sao chép GUI Iced vào L1 hoặc component egui. Audit `comp-file-browser` hiện có để quyết định tái sử dụng hay chưa cần.
5. Chạy cargo metadata, cargo tree và baseline test hợp lý. Lập MIGRATION.md: source path → destination → giữ/tổng quát hóa/để lại/viết mới → test. Ghi thiếu sót baseline riêng.
6. Kiểm tra giấy phép, giữ copyright/attribution. Không copy target, cache, secret, dữ liệu cá nhân, log riêng tư. Không chỉnh Photon gốc để làm plan này pass.

## 3. L1 — photon-framework (hạ tầng sâu)

### 3.1 Protocol, runtime và state contract

- Tái sử dụng Envelope, request ID, protocol version, client kind, expected revision, typed command/query/event, response/error nếu có. Idempotency chỉ công bố hỗ trợ khi có implementation/test.
- AppCore generic, authoritative state thuộc app, snapshot/revision, dispatch/query và event subscription. Mutation đi qua command hoặc completion event theo contract; query không đổi domain state. Xử lý revision conflict có cấu trúc.
- Runtime là thư viện tùy chọn. Cho phép host dùng executor/handle có sẵn; không runtime cho mỗi module. App đơn giản có thể gọi domain API trực tiếp.
- Queue có giới hạn, timeout/cancellation rõ ràng. Dispatch async phải được await hoặc chạy task được quản lý; không drop future. Test snapshot publish sau mutation, error khi actor đóng, race và stale result.
- State snapshot nhẹ, không serialize pixel. L1 không import kiểu Viewer, GUI hoặc decoder.

### 3.2 Lifecycle, IPC, CLI, MCP, storage

- Tái sử dụng profile dev/prod/sandbox, XDG paths, atomic storage, Unix socket, process/instance registry từ Photon nếu phù hợp. Linux là nền tảng kiểm chứng đầu tiên; ghi rõ giới hạn OS.
- IPC dùng typed protocol, message size limit, timeout, lỗi malformed/version, socket permissions, cleanup stale socket và ownership checks. Không public TCP mặc định. Không cho request debug ghi file tùy ý.
- CLI helper dùng chung, app tự định nghĩa command. MCP stdio là bridge đến cùng instance qua IPC, không tạo app state thứ hai. Protocol stdout sạch, log stderr/file; schema tool/capability phù hợp mode đang chạy.
- Lifecycle primitives cho readiness, signal/quit, cancellation, bounded shutdown. Host chọn có IPC/MCP/journal hay không. Không khởi chạy service nếu chỉ làm batch local.
- Storage atomic, lỗi không bị nuốt, profile tách biệt. Không bắt buộc database.

### 3.3 Observability và debug contract

- Structured logging/tracing: timestamp, level, app/instance/profile, request ID, operation, duration, error; không log pixel/secret mặc định. Library emit event, executable sở hữu subscriber/sink. Bounded buffers, backpressure/drop policy nếu có async log.
- Debug contract toolkit-agnostic: capability, target, request_id, deadline, optional min_revision/content_generation; result/error, artifact metadata. Không dùng egui Context, ColorImage, iced type, wgpu type ở L1.
- Các provider tùy chọn: screenshot, semantic UI tree, inspect, GUI input nếu triển khai. State/log/trace/diagnostics không cần GUI. Không provider thì Unsupported; đang init NotReady; target đóng TargetUnavailable. Không ảnh giả.
- L1 quản lý routing/timeout/error/capability, không thực hiện capture renderer. Không block actor chờ GUI nếu gây deadlock. Request/capture correlation, bounded pending requests, cleanup khi timeout/shutdown.
- Đo milestones startup/core ready/control ready/content ready/GUI frame; latency dispatch/decode/capture/quit. Monotonic clock cho duration. Metrics/debug chỉ bật khi cần; không polling/chụp liên tục.

### 3.4 Journal, replay, automation

- Tái sử dụng journal hiện có hoặc làm MVP: schema version, sequence, command envelope, outcome, revision; không ghi pixel. Phân biệt command accepted, committed và completion.
- Replay trong sandbox mới, fixture cố định, kiểm tra normalized domain state. Không replay quit/external side effect tùy tiện; ghi giới hạn determinism do clock/filesystem/decode jobs.
- Automation đơn giản JSON/JSONL: dispatch, query/assert, wait có deadline, screenshot tùy capability. Chạy ngoài actor qua control client, không deadlock chờ chính actor. Không DSL/workflow engine lớn.

## 4. L2 — Shared Components (tùy chọn, không phải GUI Framework)

### 4.1 Quy tắc trích component

- Bắt đầu bằng code Viewer và audit nguồn; tận dụng library độc lập có sẵn. Chỉ tách crate nếu có boundary dependency, test, hoặc khả năng tái sử dụng cụ thể. Nếu helper chỉ phục vụ Viewer, để trong app. Không bắt buộc đủ số crate hay tạo facade `photon-components` kéo tất cả.
- Component thuần có thể bao gồm decode/metadata, scanner, tính toán geometry, xử lý ảnh. Ví dụ `comp-image` có thể dùng chung Viewer/Browser/Editor, nhưng chỉ chọn codec mà MVP cần. `comp-file-browser` chỉ import khi cần scanner hoặc API thực tế; folder scan vẫn ngoài MVP nếu không có yêu cầu.
- Component GUI có thể bao gồm image viewport, screenshot capture, semantic descriptor, theme, toolbar hoặc dialog helper. Không có shell/runtime/render abstraction bắt buộc, không viết lại egui. Không tạo bộ widget/theme/docking đầy đủ chỉ để đón trước Browser/Editor. Dùng type toolkit trực tiếp trong component đặc thù; không tạo trait GUI đa toolkit.
- Thành phần không tự init runtime, renderer, background service hoặc global state. Host/app sở hữu lifetime, resource và config. Nếu dùng primitive L1, opt-in rõ và không kéo dependency L1 ngoài nhu cầu. Không import AppCore cụ thể, app command, app identity hoặc app state.

### 4.2 GUI cho Viewer giai đoạn 1

- App GUI chọn egui/eframe version tương thích toolchain sau khi kiểm tra manifest/API/docs thực tế; pin version. Ưu tiên Glow/OpenGL để thử nghiệm, bật X11/Wayland phù hợp môi trường. Không bật wgpu đồng thời mặc định, không đoán backend nhanh hơn khi chưa benchmark.
- App GUI sở hữu window, event loop, rendering lifecycle, layout, shortcuts, theme và dialog. Có thể dùng API egui trực tiếp hoặc chọn component L2; không phải đi qua API trung gian. Widget hiển thị texture/fit/pan/zoom geometry có thể trích nếu hữu ích; logical view state, file open, playlist và command vẫn ở L3.
- Capture helper (trong app hoặc component egui nếu đáng trích) dùng API screenshot viewport thực của phiên bản đã chọn; nhận frame pixel bất đồng bộ. Semantic descriptor stable ID, role, label, bounds/state nếu biết. App bridge gắn domain revision/generation, request ID, target. L1 chỉ định nghĩa debug contract.
- Repaint on demand khi state/texture đổi hoặc capture pending; không busy loop. Upload texture chỉ khi content generation đổi; giải phóng texture cũ. Encode PNG/I/O ngoài GUI thread nếu khả thi.
- Mỗi component chỉ bật feature cần thiết. Test riêng component thuần không GUI. Nếu trích GUI component, chứng minh bằng test/example nhỏ có thể dùng không cần Viewer hoặc framework sâu (trừ primitive L1 hẹp được giải trình); không tạo sản phẩm thứ hai. Nếu không có GUI component đủ lý do trích, ghi quyết định và test GUI helper ngay trong Viewer. Không triển khai Iced/Slint/Qt ở MVP.

## 5. L3 — ứng dụng đầu tiên: Photon Image Viewer

Phạm vi release đầu tiên: Viewer desktop thực tế với PNG/JPEG, mở một hoặc nhiều file, hiển thị fit, zoom in/out/reset, pan, next/previous trong danh sách ảnh, thông tin kích thước ảnh, trạng thái loading/error và quit. Có GUI control phù hợp, CLI/MCP, headless, screenshot, semantic UI tree, log/trace và replay. Các format nâng cao, folder scan, thumbnail, editor, archive, AI image processing, plugin là ngoài phạm vi đợt đầu. Không làm UI demo chỉ để tick framework tests. Sau MVP, tiếp tục phát triển chính Viewer này hoặc mở phase Browser/Editor theo yêu cầu. Không triển khai Browser/Editor trong đợt này.

### 5.1 Domain và pipeline ảnh

- `viewer-protocol`: typed commands/queries/events và DTO app, không decoder/runtime/GUI nếu không cần. `viewer-core`: AppCore, authoritative domain state, danh sách file/index, loading/ready/error, dimensions, generation, logical zoom/pan nếu cần automation.
- Decode ngoài GUI thread, bounded workers, giới hạn kích thước ảnh/pixel và lỗi file rõ ràng. Dùng generation/job ID bỏ kết quả stale khi đổi ảnh nhanh. MVP decode ảnh hiện tại, không scan thư mục đồng bộ lúc startup. Tận dụng logic Photon nếu độc lập và có giá trị.
- Pixel buffer ownership/Arc riêng trong process, không đưa vào serialized snapshot. GUI giữ transient input/cache/texture; không tạo authoritative state thứ hai. Fit/render geometry có thể do component L2 hoặc GUI toolkit hỗ trợ, logical view state có owner duy nhất L3.
- GUI intents và CLI/MCP cùng đi qua domain command; GUI receive snapshot/event, repaint/update texture. Core không biết toolkit. Command success không đồng nghĩa decode xong hoặc frame đã hiển thị.

### 5.2 Headless đặt ở đâu?

**Quy tắc bắt buộc cho cả ba ứng dụng:** Viewer, Browser và Editor đều phải có core độc lập GUI và có khả năng chạy headless thuần ở thời điểm triển khai ứng dụng tương ứng. Giai đoạn 1 chỉ triển khai và kiểm chứng Viewer; Browser/Editor chưa có binary hay implementation, không báo chúng đã chạy được. Không bắt buộc mọi thao tác presentation phải hoạt động headless; các capability không có provider trả Unsupported. Không tạo daemon chung bắt buộc hoặc nhân bản runtime/IPC/MCP/lifecycle code ở từng app. L1 cung cấp primitives dùng chung, L3 quyết định runner và cấu hình.

| App | Nghiệp vụ headless mục tiêu | Phạm vi hiện tại |
|---|---|---|
| Image Viewer | Mở/decode ảnh, metadata, navigation, state, replay | Triển khai và test ngay |
| Image Browser | Scan, filter/sort/search, thumbnail, quản lý file theo quyền và policy | Roadmap |
| Image Editor | Decode, layer, chỉnh sửa/filter, undo/redo, render tài liệu, export/batch | Roadmap |

Khi triển khai mỗi app mới, tạo package headless độc lập (hoặc phương án tương đương chứng minh graph), dùng cùng domain/protocol với GUI, controller định tuyến đúng app_id/profile/instance; chạy test không DISPLAY/WAYLAND_DISPLAY, kiểm tra Cargo graph không toolkit/windowing/GUI renderer, test CLI/MCP và kiểm tra capability Unsupported. Editor/Browser có thể dùng xử lý/render dữ liệu ảnh ngoài GUI nếu nghiệp vụ yêu cầu; không đánh đồng với GUI renderer hay screenshot. Không xây trước domain hay runner của Browser/Editor chỉ để đáp ứng roadmap.


Headless là runner của L3, sử dụng primitives L1 và component thuần L2 nếu cần. Không phải tầng thứ tư, không cần fw-headless crate riêng. Không import component GUI. Cùng AppCore, state, typed command và validation như GUI.

- `photon-image-viewer`: GUI runner, product mặc định.
- `photon-image-viewer-headless`: service runner không toolkit/window/renderer/display; có thể bật IPC, nhận quit/signal.
- `photon-image-viewerctl`: client, không sở hữu AppCore, điều khiển cùng instance GUI hoặc headless qua IPC. MCP chạy ở client/bridge này.
- Batch one-shot: smoke test gọi domain API trực tiếp, không bắt buộc thêm binary. Offscreen/virtual display là GUI test, không gọi là headless thuần.
- Có thể hỗ trợ `--headless` trong binary GUI nếu hữu ích, nhưng nó vẫn có GUI dependencies khi compile; không dùng làm bằng chứng headless thuần. Ưu tiên target headless riêng. Chạy khi unset DISPLAY/WAYLAND_DISPLAY, không Xvfb. GUI smoke test có thể dùng display thật hoặc ảo.
- Headless vẫn mở/decode ảnh, đọc metadata, chuyển ảnh, quản lý logical view state và replay. Screenshot cửa sổ/UI tree/input GUI trả Unsupported. Xuất pixel ảnh nguồn/đã xử lý không phải screenshot GUI.

### 5.3 Composition và Cargo workspace

Manifest minh họa, điều chỉnh theo audit. Không có nested workspace độc lập. Khi thêm Browser/Editor thực tế, bổ sung members tương ứng; không dùng glob đòi hỏi thư mục chưa tồn tại.

```toml
# Cargo.toml ở root
[workspace]
resolver = "2"
members = ["crates/framework/*", "crates/apps/image-viewer/*"]
# thêm "crates/components/*" khi có component package thật
# chọn tên/path package thực tế; GUI là sản phẩm mặc định
# default-members = ["crates/apps/image-viewer/gui", "crates/apps/image-viewer/cli"]
```

Dùng `[workspace.dependencies]` để khai báo version/path chung nếu hữu ích; member chỉ opt in dependency cần thiết. Không tạo umbrella dependency bật mọi module. Chọn edition/MSRV/resolver phù hợp nguồn/toolchain và ghi rõ. Cargo features cộng dồn: default-features=false và optional dependencies không tự đảm bảo isolation nếu package khác bật feature. `required-features` chỉ gate target, không cô lập dependency giữa binary trong cùng package. Tách package GUI/headless/CLI để có graph riêng; build từng `-p` khi kiểm chứng. Không dùng `Cargo.lock` có GUI entries làm bằng chứng headless kéo GUI: lock chung có thể liệt kê dependency của toàn workspace.

Ví dụ graph (tên package đề xuất):

```text
viewer-gui      -> viewer-core + viewer-host + egui/eframe + comp-egui-* nếu cần
viewer-headless -> viewer-core + viewer-host
viewer-cli      -> viewer-protocol + fw-cli + fw-ipc (client)
viewer-core     -> viewer-protocol + fw-runtime nếu cần + image decoder hoặc comp-image
viewer-host     -> viewer-core + fw-ipc (server) + fw-observe nếu bật
viewer-protocol -> fw-protocol
comp-egui-*     -> egui/eframe theo nhu cầu, không app crate
comp-image      -> codec thuần, không GUI hoặc app crate
fw-*            -> không L2/L3
```

Không bắt buộc viewer-core phụ thuộc actor runtime nếu có cách giữ domain thuần và runtime adapter ở host. Kiểm chứng package closure thực tế. Không tạo integration library phụ thuộc cả L1/L2 nếu bridge nhỏ đặt ở app là đủ. Các comp-* là ví dụ, không phải package bắt buộc.

### 5.4 Roadmap hai ứng dụng còn lại (không triển khai hiện tại)

| App | Nghiệp vụ dự kiến thuộc L3 | Hạ tầng dùng lại |
|---|---|---|
| Image Browser | Danh sách thư mục, tìm kiếm/lọc/sort, thumbnail, chọn ảnh, mở Viewer/Editor | Protocol, runtime, IPC, debug, logging, component GUI chọn lọc |
| Image Editor | Document/layers, chỉnh sửa, undo/redo, import/export, save | Protocol, runtime, storage, journal, debug, component GUI hoặc toolkit khác |

Các phạm vi trên chỉ định hướng kiến trúc, không phải cam kết tính năng. Khi bắt đầu mỗi app, bổ sung package mới vào workspace, lựa chọn module L1 và L2, định nghĩa domain/host/bridge riêng, kiểm thử graph riêng. Chỉ tổng quát hóa hạ tầng khi nhu cầu mới chứng minh cần thiết; không phá API Viewer tùy tiện. Không đưa undo/redo nghiệp vụ Editor hoặc thumbnail Browser vào journal/debug framework.

## 6. Runtime và lifecycle

- Host executable tạo một owner runtime async nếu cần. GUI event loop chạy theo yêu cầu OS/toolkit (thường main thread); IPC/runtime async giao tiếp qua channel/snapshot/event, không chặn GUI. Bounded background workers xử lý decode/I/O/encoding. Không runtime riêng cho từng IPC/MCP/debug subsystem.
- Startup phân biệt core_ready, control_ready, content_ready, gui_frame_ready. CLI status trả readiness/capability. Ưu tiên first image; không chờ debug/journal tùy chọn để render. Không báo IPC ready trước listen. Không init GUI trong headless.
- Shutdown coordinator ở L3 dùng primitives L1. GUI close, quit IPC, SIGINT/SIGTERM đi cùng chính sách: ngừng nhận request mới, hoàn thành/hủy pending request, cancel task không thiết yếu, flush dữ liệu quan trọng, close GUI/transport, cleanup socket/registry, process exit. Quit ACK phải có cơ hội được gửi trước close transport.
- Tokio spawn_blocking đã bắt đầu không thể abort cưỡng bức bằng JoinHandle::abort; dùng bounded workers, cooperative cancellation nơi khả thi và bỏ kết quả stale. Timeout future không đảm bảo process exit. Nếu hard deadline với blocking job là bắt buộc, cân nhắc subprocess sau khi có số đo. Không process::exit(0) để che cleanup/data loss.

## 7. Debug bridge và tính nhất quán screenshot

```text
Agent -> CLI/MCP -> IPC -> L1 Runtime -> L3 AppCore
                         |                |
                         |         revision / content generation
                         |                v
                         |          L3 GUI runner -> toolkit render
                         |                              |
                         +-> L3 Debug Bridge -> toolkit/component Capture / UI tree
                             <- result + frame metadata <-
Agent <- response / artifact <- L1 Debug contract
```

- L1 sở hữu debug contract/capability/routing. Toolkit và component GUI (nếu trích) cung cấp capture và semantic inspection primitives; app trực tiếp triển khai nếu không có component. L3 bridge chuyển kiểu dữ liệu, ánh xạ viewport/window, domain revision/generation, quyền và request ID. Không dependency L1 → L2; bridge ở L3. Component capture không cần import L1.
- Pipeline tách command accepted → state committed → content ready → GUI frame rendered → capture. Request screenshot có target, request_id, deadline, optional min_revision/generation. Bridge wake event loop, không giữ actor lock khi await GUI.
- Capture thật từ API toolkit/backend đã pin; result width/height, encoding, timestamp, frame_id/rendered_revision nếu chứng minh được, artifact path hoặc bytes. Không gán revision mới nhất nếu frame còn cũ. Không thể đáp ứng barrier nghiêm ngặt thì trả timeout/unsupported, không báo thành công. Không screenshot desktop mặc định. Ghi scope (native dialogs/decorations có thể không nằm trong frame).
- Semantic UI tree do app/adapter khai báo, stable IDs, role/label/bounds/state; không tuyên bố native accessibility/widget tree đầy đủ nếu chỉ semantic descriptors. Input automation tùy chọn: phân biệt domain dispatch và GUI click/shortcut thật. Kiểm chứng ít nhất một GUI action nếu harness khả thi, không gọi command rồi báo đã test click.
- Headless không đăng ký GUI provider. Capability theo instance/mode; Unsupported, NotReady, TargetUnavailable và deadline rõ ràng. Hủy pending capture khi caller disconnect/shutdown, hạn chế size và vị trí artifact. PNG encode/file write ngoài GUI thread nếu khả thi, atomic output. CLI `--output` có thể copy artifact ở phía client, không cấp quyền IPC ghi bất kỳ path nào.

## 8. CLI và MCP contract (mục tiêu, phải xác minh cú pháp cuối)

```bash
photon-image-viewer --profile sandbox --instance demo fixtures/a.png fixtures/b.jpg
photon-image-viewerctl --profile sandbox --instance demo status
photon-image-viewerctl --profile sandbox --instance demo capabilities
photon-image-viewerctl --profile sandbox --instance demo query state
photon-image-viewerctl --profile sandbox --instance demo open fixtures/a.png
photon-image-viewerctl --profile sandbox --instance demo next
photon-image-viewerctl --profile sandbox --instance demo previous
photon-image-viewerctl --profile sandbox --instance demo zoom 1.5
photon-image-viewerctl --profile sandbox --instance demo debug screenshot --output shot.png
photon-image-viewerctl --profile sandbox --instance demo debug ui-tree
photon-image-viewerctl --profile sandbox --instance demo debug inspect
photon-image-viewerctl --profile sandbox --instance demo logs
photon-image-viewerctl --profile sandbox --instance demo trace startup
photon-image-viewerctl --profile sandbox --instance demo journal export --output session.jsonl
photon-image-viewerctl --profile sandbox --instance demo automation run scenarios/smoke.json
photon-image-viewerctl --profile sandbox --instance demo mcp
photon-image-viewerctl --profile sandbox --instance demo quit
```

Headless: launch `photon-image-viewer-headless --profile sandbox --instance headless ...`, dùng ctl cùng contract trỏ instance headless. Không launch GUI và headless cùng một instance name nếu chưa định nghĩa collision policy. CLI JSON ổn định, exit codes có ý nghĩa, timeout hữu hạn. MCP tools tương đương status/capabilities/dispatch/query/screenshot/ui_tree/diagnostics phù hợp capability; test initialize/tools/list/tools/call qua stdio. Log không lẫn stdout protocol. Không nhúng base64 screenshot vào log. README/CLI.md ghi cú pháp thực tế, không liệt kê lệnh chưa có như đã triển khai.

## 9. Kịch bản kiểm chứng bằng AI Agent

A. GUI: launch sản phẩm với hai fixture khác màu/đặc trưng, chờ readiness có deadline; query state; next; assert index/path/revision; chờ decode completion; zoom; chờ frame tương ứng; capture PNG thật; kiểm tra kích thước và vùng ảnh hiển thị fixture thứ hai, không chỉ file tồn tại. UI tree chứa image view/controls. Kiểm tra GUI action nếu harness có. Export journal, quit, xác minh process/socket cleanup.

B. Headless: chạy không DISPLAY/WAYLAND_DISPLAY; gửi cùng command/query; so sánh normalized domain state với GUI; screenshot/UI tree Unsupported; replay journal vào sandbox mới; assert state; quit và cleanup.

C. MCP: initialize, list/call, dispatch/query thật, screenshot khi GUI có provider. Không log lẫn stdout, timeout khi instance mất. CLI/MCP không bypass validation.

D. Failure: file không tồn tại/ảnh hỏng/quá giới hạn, revision conflict, malformed IPC, stale socket, timeout, đổi ảnh liên tiếp, capture khi window đóng, quit khi decode/capture đang chạy. Không treo, không panic; lỗi có cấu trúc.

E. Shared components: test riêng từng component đã trích, không app crate; chứng minh non-GUI component không toolkit, GUI component dùng được độc lập Viewer. Nếu chưa có lý do trích GUI component, test helper tại Viewer và ghi lý do; không tạo wrapper/fixture package rỗng. Không tạo project/app sản phẩm thứ hai.

F. Minimal deep library: test riêng fw-protocol/fw-storage, không runtime/IPC/GUI ngoài nhu cầu. Chứng minh bằng resolved graph.

G. Multi-app isolation: test hai app_id giả lập cùng profile/instance name, socket/registry/log/artifact/config không ghi đè; request routing không gửi nhầm app; hai AppCore test khác command/state dùng cùng L1 API. Test bằng fixture nhỏ, không tạo app sản phẩm giả. Kiểm tra không dependency Browser/Editor trong graph Viewer. Nếu helper được trích riêng, ghi rõ consumer thực tế.

Fixtures do test tạo hoặc license rõ; không cần mạng hoặc ảnh cá nhân. Scenario test có deadline, cleanup cả khi assertion fail.

## 10. Build, test và dependency gates

Tất cả lệnh chạy từ cùng root workspace; package names theo manifest thực tế.

```bash
cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
# Các build riêng để kiểm tra graph isolation:
cargo build --release -p viewer-gui
cargo build --release -p viewer-headless
cargo build --release -p viewer-cli
cargo test -p fw-protocol
cargo test -p fw-storage
# Với từng component thật, thay PACKAGE bằng tên package trong manifest:
# cargo test -p PACKAGE
# cargo tree -p PACKAGE -e normal,build
cargo tree -p viewer-headless -e normal,build
cargo tree -p viewer-cli -e normal,build
cargo tree -p fw-runtime -e normal,build
cargo tree -p viewer-headless -e features
```

- Default build root hướng tới sản phẩm GUI + controller; headless build riêng không kéo GUI. Không dùng `--workspace` hoặc `--all-features` làm bằng chứng clean headless. Kiểm tra từng combination hợp lệ và từng target OS bằng cargo metadata/tree. Nếu dùng backend feature loại trừ nhau, không ép all-features.
- Script/check kiểm tra dependency closure normal/build của mọi L1 crate không có L2/L3/toolkit/renderer; dev dependencies của test L1 cũng không cần GUI. L2 không L3; component thuần không GUI; mọi dependency L1 của L2 (nếu có) được giải trình và kiểm tra; headless không GUI; CLI không GUI/decoder/actor nếu không cần. Lockfile chung không phải graph build.
- Unit test protocol serialization, revision/dispatch/snapshot, timeout/cancellation, storage atomic, provider unsupported, journal/replay, generation stale. Integration test IPC/CLI/MCP/headless/scenarios. GUI smoke cần display thật/ảo phù hợp; nếu không có, ghi chưa kiểm chứng. Mock provider chỉ test contract, không thay screenshot thật.

## 11. Benchmark

Release build, cùng máy/backend/fixture, ghi toolchain, flags, OS/display, warm/cold methodology, tối thiểu 10 lần mỗi cấu hình nếu khả thi, median/p95. Đo process start → core ready → control ready → first window/frame → first image frame; command latency, decode, screenshot, quit request → actual process exit, peak RSS, binary size. First frame submitted không đồng nghĩa compositor đã present. So sánh Viewer egui với Photon gốc nếu tương đương điều kiện; không cam kết nhanh hơn khi chưa đo. So sánh headless/GUI build graph và size. Không thêm instrumentation nặng mặc định.

## 12. Checkpoint triển khai

1. Audit nguồn, baseline, migration map; tạo đúng **một** workspace project đích với roadmap ba app và chỉ package Viewer đang hoạt động.
2. Extract L1 crate cần thiết, build/test độc lập, dependency gate.
3. L3 viewer protocol/core + headless runner + CLI/IPC/MCP; vận hành thật từ command, test không display.
4. Trích L2 components cần thiết từ nguồn/Viewer, kiểm thử độc lập; app chọn egui trực tiếp. Không xây GUI Framework mới. Không có component phù hợp thì ghi quyết định giữ code trong app.
5. L3 GUI Viewer hoàn chỉnh phạm vi MVP; nối cùng domain/runtime; kiểm tra mở ảnh, navigation, fit/zoom/pan/error.
6. Debug bridge, screenshot thật, semantic UI tree, consistency barrier; GUI scenario và MCP.
7. Journal/replay/automation MVP, fault tests, shutdown và benchmark.
8. Multi-app isolation tests; docs/README/AGENTS, report, clean checkout build/run/test; hoàn thiện Viewer trong phạm vi đã định và ghi roadmap Browser/Editor.

Sau mỗi checkpoint ghi file thay đổi, test command/result, blocker và quyết định. Tiếp tục phần khả thi khi môi trường GUI thiếu; không đánh dấu GUI đã pass. Không mở rộng phạm vi ngoài MVP. Không dừng ở việc trích framework mà không hoàn thành Viewer.

## 13. Definition of Done

- Một repository/Cargo workspace Photon, mục tiêu ba ứng dụng và một framework nội bộ và nhóm component tùy chọn; Viewer là sản phẩm duy nhất được triển khai trong giai đoạn 1. Browser/Editor chỉ trong roadmap, không crate rỗng, không graph dependency. Không tách repo cho framework, components và apps.
- Test multi-app isolation pass: app_id khác nhau không đụng socket/profile/artifact/state; runtime generic dùng được với ít nhất hai AppCore test khác nhau. Không suy diễn Browser/Editor hoạt động khi chưa triển khai.
- L1 không GUI/nghiệp vụ; L2 không app dependency, không sở hữu app state/policy; component thuần không GUI, GUI component không bắt buộc; app composition rõ. Có bằng chứng graph cho minimal L1, từng component thực tế, GUI, headless và CLI. Tái sử dụng sau này không yêu cầu tách repo hiện tại.
- Viewer mở/hiển thị ảnh thật, controls hoạt động, có error handling. GUI và headless dùng cùng AppCore/validation; CLI/MCP điều khiển thật cùng instance qua IPC.
- Headless compile/run không toolkit/display; screenshot/UI tree Unsupported. Screenshot GUI thật có target/frame metadata và barrier hoặc ghi giới hạn trung thực; semantic UI tree có contract rõ.
- Logs/traces/state/journal/replay/automation chạy được trong phạm vi MVP; startup/shutdown và stale decode/capture được kiểm thử. Không service dư thừa mặc định.
- Test report ghi command/exit code, graph, screenshot artifact (nếu thực hiện được), benchmark methodology/results, commit nguồn và migration map, quyết định tự chọn, giới hạn, implemented/verified/not verified/deferred. Photon gốc nguyên vẹn.

## 14. Lệnh giao việc cho Agent

Đọc toàn bộ PLAN v6 này. Audit repository Photon nguồn và môi trường. Triển khai một project Photon duy nhất (một Git repo, một Cargo workspace), kiến trúc ba tầng: L1 photon-framework dùng chung, L2 shared components (GUI và non-GUI, tùy chọn, không phải GUI framework), L3 các ứng dụng photon-image-viewer, photon-image-browser, photon-image-editor. Giai đoạn này chỉ hoàn thiện Image Viewer thật cùng những module L1/L2 nó cần; Browser/Editor chỉ ghi roadmap. Không tạo project/framework/app demo riêng hoặc crate rỗng. Mỗi app tương lai sở hữu core/state/protocol/host, chọn dependency và toolkit riêng; bắt buộc hỗ trợ headless thuần khi app đó được triển khai. Giai đoạn này chỉ kiểm chứng headless của Viewer. Không ép app chung daemon hoặc runtime. Giữ framework không phụ thuộc app, component hoặc GUI; app chọn toolkit trực tiếp; chỉ trích component tái sử dụng có lý do rõ, không bao bọc toàn bộ toolkit. Dùng app_id/profile/instance namespace và test isolation. Tái sử dụng code đã có, chỉ trích component GUI hoặc non-GUI nếu có nhu cầu thực tế. Chạy checkpoint 1–8, build/test sau mỗi checkpoint, chạy Viewer GUI/headless/CLI/MCP, kiểm chứng screenshot, automation và benchmark. Không overengineering, không sửa nguồn Photon gốc, không push/publish nếu chưa được phép. Báo cáo đường dẫn project, lệnh thực tế, dependency graphs, bằng chứng, giới hạn và roadmap chưa triển khai.
