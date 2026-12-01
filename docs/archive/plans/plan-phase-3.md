# Phase 3 (revision 2) — Image Viewer: Fast Image Loading, Adaptive I/O, Thumbnail Pipeline & Filmstrip

## 0. Chỉ thị cho AI Code Agent

Đây là bước mở rộng của Photon hiện có sau Phase 1 (PLAN v6) và Phase 2 (Desktop GUI Components). Không viết lại project, không tạo workspace/repository mới, không triển khai Image Browser hoặc Image Editor. Chỉ mở rộng Image Viewer. Giữ nguyên ba tầng Framework / Shared Components / Applications, nguyên tắc app-local components, GUI tùy chọn và headless-first.

Đọc AGENTS.md, Cargo manifests, tài liệu kiến trúc, trạng thái working tree, các báo cáo phase trước. Audit implementation đang có: danh sách ảnh, navigation, decoder, cache, scanner, runtime, worker, GUI loop, settings, debug. Tái sử dụng trước khi bổ sung. Không mặc định các phase trước đã hoàn thành. Bảo toàn thay đổi của người dùng; không push/publish khi chưa được phép. Nếu thiếu nền tảng thì báo blocker và giải quyết tối thiểu phần cần thiết, không tự chạy lại toàn bộ phase.

## 1. Mục tiêu và phạm vi

- Filmstrip ngang ở cạnh dưới Viewer, hiển thị thumbnail của danh sách ảnh hiện tại; chọn thumbnail để mở ảnh tương ứng bằng command/navigation đang có.
- Nút toggle trên toolbar, có tooltip, trạng thái active, keyboard accessibility; khi ẩn thì ảnh chính nhận lại vùng hiển thị và thumbnail pipeline ngừng phát sinh công việc.
- Ảnh chính luôn được ưu tiên; không chờ scan thư mục, cache disk, thumbnail hoặc prefetch để hiển thị ảnh đầu tiên.
- Filmstrip chỉ render và yêu cầu thumbnail trong viewport cộng một vùng đệm nhỏ; hỗ trợ thư mục lớn, không tạo texture cho mọi file.
- Dùng lại scale, font, theme, icon, widget từ Phase 2; không bổ sung desktop wrapper khác.
- Giữ hoạt động headless, CLI, IPC, MCP, screenshot, UI tree, journal/replay và lifecycle hiện tại. Không thêm dependency GUI vào core hoặc headless.

Không thuộc phạm vi: Image Browser, Editor, database thumbnail lớn, daemon chung, rewrite renderer, fork egui, GPU compute mới, slideshow hoặc file management mới. Tái sử dụng prefetch hiện có; nếu thiếu, chỉ bổ sung directional prefetch nhỏ sau khi main image và navigation ổn định, có thể tắt trên ổ chậm. Không mở rộng thành feature độc lập trong phase này.

## 2. Audit và baseline

Ghi revision, package/binary thực tế, phiên bản egui/eframe, backend, worker budgets và dependency closure. Xác minh workflow mở ảnh từ CLI/file manager, nhiều ảnh, single file, chuyển thư mục, close. Chạy test hiện có, GUI/headless/CLI/MCP smoke tests nếu môi trường cho phép. Đo cold/warm first main image, first interactive frame, next image, idle CPU/RSS, shutdown; lưu điều kiện đo và raw samples. Nếu filmstrip/cache đã tồn tại, bổ sung phần thiếu thay vì giữ hai đường xử lý.

## 3. Phân tầng và ownership

| Tầng | Trách nhiệm |
|---|---|
| L1 Framework | Primitive runtime, task, cancellation, tracing đã có; không biết ảnh/thumbnail/filmstrip. |
| L2 Shared Components | Tái sử dụng scanner, image decoder, resize, metadata/cache thuần dữ liệu nếu có. Chỉ extract thumbnail generator/cache khi interface thực sự generic; không phụ thuộc egui hoặc app. |
| L3 Viewer core | Danh sách ảnh, định danh, selection, navigation, load generation và typed command chung. |
| L3 Viewer app-local | Filmstrip layout, visible-range calculation, thumbnail coordinator, GUI texture cache, toggle, preference và bridge. |

Không bắt buộc tạo crate mới. Component nhỏ là module. Ví dụ cấu trúc (điều chỉnh theo code hiện có):

```text
crates/apps/image-viewer/
  ...
  gui/components/filmstrip.rs
  gui/components/toolbar.rs
  gui/thumbnail_coordinator.rs
  gui/thumbnail_textures.rs
  core/...                       # danh sách và điều hướng hiện có
crates/components/...
  image/thumbnail.rs             # chỉ khi phù hợp component hiện có
```

App sở hữu runtime/worker, policy, cache budgets, preference persistence; component không tạo Tokio runtime, global pool hoặc thread riêng không kiểm soát. Không đưa Pixel buffers, TextureHandle, egui types vào snapshot/IPC state. Dùng Arc hoặc ownership transfer cho pixel data, hạn chế clone. Không đưa cache bitmap vào journal.

## 4. UX và toggle

- Filmstrip dưới canvas, chiều cao mặc định đề xuất 96 logical points (điều chỉnh theo tokens hiện có), thumbnail aspect-fit, không kéo méo, placeholder có kích thước cố định.
- Highlight ảnh hiện tại theo stable ID; click thumbnail gửi đúng command mở/chọn đang dùng; navigation keyboard/CLI cập nhật selection và scroll-into-view khi cần. Không giật scroll mỗi frame hoặc ép người dùng đang cuộn quay về selection.
- Horizontal scrolling (wheel/trackpad phù hợp; không chiếm gesture zoom/pan khi con trỏ ở canvas), focus/keyboard và screen reader semantics theo khả năng backend. Không hardcode màu/size font/scale ngoài Phase 2.
- Toggle idempotent: nút toolbar có checked/active state, tooltip Hiện/Ẩn filmstrip; có thể dùng menu action hiện có. Không bắt buộc shortcut mới nếu xung đột. Không mở lại ảnh khi toggle, không thay đổi index hoặc zoom một cách bất ngờ; fit mode tính lại vùng canvas khi đổi layout, giữ manual zoom/pan theo policy hiện có.
- Đề xuất mặc định OFF ở profile mới để ưu tiên startup và giữ giao diện hiện tại; lưu preference bằng storage hiện có theo app/profile. Nếu Viewer đã có setting thì giữ mặc định và migration của nó. Không lưu trạng thái transient như pending jobs/texture IDs.
- ON: lazy activate pipeline, yêu cầu visible tiles sau khi main image đã được ưu tiên; dùng cache hits ngay, hiển thị placeholder cho phần chưa sẵn sàng. OFF: hủy pending thumbnail requests, tăng visibility epoch hoặc tương đương, dừng prefetch thumbnail/cache work không cần, bỏ kết quả cũ, thu hồi GPU textures khi thích hợp (có thể giữ RAM cache nhỏ theo budget). Không hủy main image hoặc folder scan cần cho navigation chỉ vì filmstrip OFF. Không start thumbnail service ở headless hoặc khi filmstrip chưa bao giờ bật.
- Empty/single-image/scan pending/error: layout ổn định, không panic, không vòng lặp retry; giữ ảnh chính. Nếu list update/reorder, selection theo stable identity, không dựa vào index cũ.

## 5. Danh sách ảnh và startup

Reuse source list hiện có: single-file mở trong folder, explicit list nhiều file, archive nếu được Viewer hỗ trợ. Filmstrip phản ánh chính xác thứ tự navigation; không tạo scanner, sort order hoặc source-of-truth thứ hai. Với single-file, decode ảnh chính độc lập với scan; trả danh sách/metadata sau, merge theo cơ chế hiện có. Nếu hiện tại scan là đường blocking trước decode, thay đổi tối thiểu để tách nó khỏi critical path và test navigation lúc scan chưa xong. Không stat/decode mọi ảnh chỉ để tạo strip. Scan chạy background nếu blocking, bounded, generation-aware. Folder change, list change, file deleted/modified, symlink, Unicode path, Windows path phải được xử lý. Không mở ảnh ngoài explicit list theo giả định của filmstrip.

### 5.1 Critical path và scanner nhẹ (bắt buộc trước filmstrip)

- Single-file open: mở/đọc/decode file được chọn trực tiếp; không chờ parent enumeration, sort, metadata, canonicalization của mọi file, cache thumbnail hoặc prefetch. Không chặn GUI/actor. Khi nguồn có sẵn, publish content-ready và frame-ready riêng; scan không được là điều kiện để render ảnh chính.
- Trên ổ nhanh có thể scan song song sau khi foreground đã được admit nếu benchmark không cho thấy tranh chấp. Trên HDD, mount chậm hoặc unknown, mặc định defer scan đến khi foreground read hoàn tất hoặc frame đầu xuất hiện; tránh để một scan lớn đang chạy giữ toàn bộ I/O capacity. Explicit list không tự động scan parent.
- Reuse comp-file-browser/scanner đã có nếu phù hợp; audit implementation NTFS/FUSE, tránh viết scanner thứ hai. Chế độ name-first: đọc tên qua read_dir, lọc extension case-insensitive theo danh sách codec hiện có, lưu ứng viên gọn nhẹ, không stat/canonicalize/probe/EXIF/open/cache lookup cho từng ứng viên trong first pass. Dùng directory-entry type nếu có và chi phí phù hợp; không giả định DirEntry::file_type() luôn zero syscall. Xác minh type/metadata khi mở, tạo thumbnail hoặc khi sort/filter thực sự yêu cầu. Xử lý thư mục có đuôi ảnh, symlink, file hỏng, permission, non-UTF8 Unix path và Unicode Windows; không biến tên file thành lossy identity. Không bỏ hỗ trợ format không có extension nếu app đã có policy tương ứng; fallback probe theo nhu cầu, không probe toàn folder mặc định.
- Scan có bounded batch, cancellation cooperative giữa entries/batches, collection epoch, lỗi riêng từng entry và trạng thái partial/ready/error. Không copy/sort full list ở mỗi batch; publish progress theo throttle, số file đã tìm thấy nếu chưa biết tổng. Giới hạn memory theo đo, lưu entry gọn nhẹ; giữ ổn định danh sách và selection theo ID. Default: sort một lần rồi publish navigation list hoàn chỉnh; có thể publish partial list nếu UX xác định rõ thứ tự tạm, không cho Next/Previous sai thứ tự sort cuối hoặc làm filmstrip nhảy liên tục. Khi scan pending, Next/Previous trả trạng thái loading rõ hoặc queue intent có giới hạn theo contract hiện có; không block. Metadata sort/filter hiện có được giữ chính xác và thực hiện lazy/background theo nhu cầu, không ép mọi sort thành name-only.
- Filmstrip OFF vẫn hỗ trợ Next/Previous: scan nhẹ theo navigation policy, không sinh thumbnail work. Thư mục đổi/close: drop pending scan, ignore stale results; syscall đang block có thể không hủy ngay, không tuyên bố hard timeout cho mọi filesystem. Không đưa filesystem-specific policy vào L1.

### 5.2 Adaptive I/O admission — HDD, NTFS, SSD và remote

Phân biệt storage medium, filesystem, driver/mount, locality và mức độ trễ thực tế. NTFS không đồng nghĩa HDD; Windows native NTFS, Linux ntfs3 và ntfs-3g/FUSE có thể khác nhau. Không hardcode filesystem là nhanh/chậm. Dùng detector hiện có nếu có; nếu không, thêm probe best-effort ngoài critical path, cache theo volume/mount, unknown fallback conservative. Không cần quyền admin, không ép truy cập sysfs/WMI hay subprocess lúc startup. Network/removable/virtual/RAID không xác định được chắc chắn thì báo Unknown, không bịa classification.

| Profile khởi điểm | Main foreground | Background thumbnail reads | Main prefetch | Scan |
|---|---|---|---|---|
| Fast SSD/NVMe | 1 reserved admission | 2–4 tùy budget | 0–1 | 1 |
| HDD / slow mount / Unknown | 1 reserved admission | 1 | 0 mặc định | 1, defer/throttle |
| Remote / high latency | 1 reserved admission | 1 | 0 mặc định | 1, defer/throttle |

Các giá trị chỉ là điểm xuất phát, phải tính tổng I/O đồng thời trên cùng volume, không cộng cứng từng cột. Khi foreground pending, ngừng admit background reads mới trên volume tương ứng; trên conservative mode scan/read/thumbnail/prefetch cùng chia sẻ admission budget, không chỉ giới hạn worker CPU riêng. Không kỳ vọng priority queue hoặc cancellation preempt được OS read/decoder đã chạy. Tách I/O budget khỏi CPU decode/resize budget khi API hiện có cho phép, không ép buffer toàn file chỉ để đạt tách luồng, tính memory in-flight; các job vừa read vừa decode phải giữ budget phù hợp. Không tạo thread/pool cho từng volume; bounded queue, permit trước submit, fairness/cooperative yielding khi có thể. Cache disk I/O cũng có budget, không tranh foreground trên cùng thiết bị.

Cấu hình app-level: Auto (default), Fast, Conservative, Manual (bounded); có thể tái sử dụng settings tương đương, không bắt buộc thêm settings UI mới nếu CLI/config đủ. Auto dựa trên best-effort detection + thời gian I/O quan sát được (tách queue wait/CPU decode khỏi read nếu đo được), dùng hysteresis/min sample/cooldown hoặc chỉ chọn profile conservatively nếu chưa có evidence để thích ứng; tránh oscillation. Không tạo synthetic disk benchmark khi mở ảnh. Diagnostics nêu source/reason, profile, budget, observed latency, pending/running và defer events. Prefetch chỉ khi idle/foreground ready, theo hướng navigation, giữ cache nhỏ; khi Next liên tục ưu tiên latest requested image, bỏ pending cũ, discard stale completion. Không làm giảm chất lượng main image.

## 6. Virtualization và render

Dùng horizontal ScrollArea của egui phiên bản đã pin, tính visible index range từ viewport, fixed tile extent + spacing, clamp vào list len; reserve virtual content width nhưng chỉ tạo widget cho visible range cộng overscan nhỏ (đề xuất 2–4 tile mỗi phía). Có thể dùng `show_viewport` nếu API phù hợp; `show_rows` là API cho hàng dọc, không dùng mù quáng cho filmstrip ngang. Kiểm tra total extent, empty range, resize, scale change, scroll jump và danh sách lớn. Stable widget IDs theo item identity, không phụ thuộc index duy nhất.

Thumbnail target size lấy từ tile logical size * effective pixels_per_point đúng một lần; dùng size buckets hữu hạn (ví dụ 128/192/256/384 px, chọn bucket đủ lớn trong budget), không tái decode mỗi biến động scale nhỏ. Ảnh chính zoom độc lập với UI scale và thumbnail size. Chỉ upload texture hợp lệ trên GUI/render path theo yêu cầu của backend; giới hạn texture uploads mỗi frame theo count/byte/time budget, ưu tiên ảnh chính. Không gọi set_fonts hoặc reset style do thumbnail. Trigger request_repaint khi có kết quả/interaction, không busy repaint liên tục.

## 7. Pipeline: async coordination + bounded blocking workers

```text
GUI / IPC selection -> authoritative Viewer Core -> main image decode -> main texture -> frame
GUI viewport/toggle -> thumbnail coordinator -> RAM cache / optional disk cache
                                           -> bounded queue -> decode/resize worker
                                           -> result channel -> validation -> GUI texture
```

Dùng existing runtime/channel/pool nếu có. Async điều phối queue, event, cancellation và result; CPU decode/resize và blocking file I/O chạy ngoài GUI và actor thread. Sync decoder vẫn là sync component, không cần phụ thuộc Tokio chỉ vì app dùng async. Không tạo task/OS thread cho mỗi ảnh trong folder; không submit hàng nghìn spawn_blocking rồi mới giới hạn concurrency. Nếu dùng Tokio, cấp permit trước submit, quản lý bounded queue tại app. `spawn_blocking` đang chạy không thể bị abort cưỡng bức; cancellation cooperative giữa các bước có thể hủy, discard stale results nếu decode không interruptible. Không block GUI hoặc actor chờ permit, worker, file I/O hay channel đầy.

Policy ưu tiên: main image đang được yêu cầu > main texture upload > visible thumbnail (gần viewport center/selection trước) > overscan > optional disk writes. Nếu có prefetch ảnh kế tiếp, giữ policy hiện có nhưng không để nó hoặc thumbnail chiếm slot dành cho current image. Bảo đảm main decode có execution capacity riêng bằng reservation/priority admission hoặc foreground worker hiện có; queue priority đơn thuần không preempt job đang chạy. CPU, disk I/O và memory vẫn có thể tranh chấp, nên giảm background concurrency trong startup hoặc rapid navigation. Không đòi tuyệt đối OS priority. Baseline cấu hình thumbnail concurrency 1–2 worker, max 64 queued jobs và 2–4 uploads/frame là điểm xuất phát để đo, không phải benchmark hay giới hạn bắt buộc; tính cả decoder internal parallelism và CPU count. Không tạo nhiều pool trùng chức năng.

Deduplicate theo thumbnail key, gộp demand khi nhiều request cùng key. Chỉ enqueue delta của visible/overscan set; bỏ pending không còn cần, bounded queues (request và result), không giữ pixel buffers vô hạn ở channel. Có backpressure không chặn GUI. Đảm bảo completion/error/cancel giải phóng permit và in-flight key. Cache lookup không block UI nếu disk I/O; main decode result không xếp sau hàng loạt thumbnail results. Khi queue đầy drop/defer low priority trước; đảm bảo visible requests có thể retry theo event có kiểm soát, không enqueue lại mỗi frame.

Generation / identity:
- collection epoch (folder/list/source thay đổi), visibility epoch (toggle), stable image identity + content version + size bucket.
- Main navigation generation hiện có tiếp tục độc lập; kết quả thumbnail không thay đổi ảnh chính.
- Validate trước khi upload/hiển thị; stale result không gắn vào item khác, không làm sống lại strip đã tắt. Có thể lưu kết quả còn hợp lệ vào RAM cache nếu policy cho phép, nhưng không tiếp tục disk work sau disable/shutdown chỉ vì kết quả stale.
- Rapid scroll/toggle/Next không gây queue tăng vô hạn, không flash nhầm ảnh, không leak texture.

## 8. Decode, cache và lỗi

Ưu tiên decoder hiện có, EXIF orientation nhất quán với main image. Nếu codec hỗ trợ embedded thumbnail hoặc scaled decode an toàn, tận dụng sau khi kiểm tra orientation, aspect, quality, size; không mở rộng codec library nếu chưa cần. Fallback decode rồi downsample; giới hạn dimension, decoded byte estimates, concurrent pixel memory và lỗi malformed/corrupt/unsupported. Không giả định file nhỏ có decoded memory nhỏ. Không tạo full-resolution texture cho thumbnail. Không giảm quality ảnh chính để đạt metric thumbnail.

Cache key: source identity (path/collection ID hoặc archive entry theo model hiện có), content fingerprint/version (mtime + size hoặc metadata mạnh hơn khi cần), target size bucket, orientation/algorithm version. Không dùng basename hay index đơn thuần. Handle changed/deleted file; revalidate theo policy hiện có, không stat từng item mỗi frame. Negative cache lỗi có TTL/invalidation, không spam decode/log. Placeholder distinct loading/error, retry explicit hoặc file version thay đổi.

- RAM thumbnail cache: LRU/weighted by bytes, budget riêng với main-image cache (đề xuất bắt đầu 32 MiB CPU pixels, 32 MiB estimated GPU thumbnail textures, điều chỉnh theo đo). Account in-flight decoded buffers riêng; bound result queue và memory spikes, eviction không xóa current main texture. GPU estimated bytes không phải đo VRAM thật.
- Disk cache: tái sử dụng nếu có. Nếu chưa có, RAM-only đủ cho checkpoint đầu tiên; chỉ bổ sung persistent cache nếu có nhu cầu warm reopen/benchmark. Dùng app/profile cache directory hiện có, versioned key, atomic writes, max bytes/age, background eviction; không ghi cạnh ảnh gốc. Cache lỗi/missing/disk full không được làm hỏng Viewer. Không dùng database/daemon mới chỉ cho filmstrip. Không block startup đọc toàn bộ cache hoặc shutdown flush cache không quan trọng. Document policy privacy của thumbnail cache và clear action nếu persistent.
- Lazy initialization; giữ main-image cache budget/policy hiện có, không làm thay đổi feature không liên quan.

## 9. Debug, CLI/MCP và headless

GUI interaction gửi typed command hiện có cho nghiệp vụ selection; toggle là app preference/UI state. Dùng chung debug command/query bridge hiện có để AI Agent có thể toggle và inspect nếu framework/app contract hỗ trợ; không tạo đường control riêng, không nhét GUI state vào deep framework. Nếu cần command mới, chọn additive typed set-visible (idempotent) thay vì chỉ toggle, trả capability/error rõ. Ví dụ minh họa, không tuyên bố lệnh có sẵn: viewerctl dispatch ... SetFilmstripVisible {visible:true}; viewerctl query ... FilmstripStatus. Dùng tên/lệnh thực tế sau audit. GUI-only action trong headless trả unsupported/capability absent, không giả screenshot hoặc fake UI tree.

Expose diagnostics tùy chọn qua cơ chế sẵn có: visible flag, selected ID, viewport range, demanded keys count, queued/inflight by priority, cache hit/miss/bytes, stale/canceled/error count, decode/upload timing, thumbnail ready count. Không expose pixel data, full sensitive paths hoặc dump log mỗi frame mặc định. UI tree nếu có: toggle checked state, visible tiles IDs, selected/loading/ready/error; không tạo hàng nghìn semantic nodes ngoài viewport. Screenshot chờ frame/generation đúng: main content ready và filmstrip frame tương ứng, optional wait visible thumbnails ready có timeout; không coi command accepted là pixels rendered. Giữ journal/replay không phụ thuộc worker timing: replay selection/toggle, assert semantic state; không yêu cầu bitmap equality giữa OS/renderer.

Headless binary/package build không kéo egui/eframe/winit hoặc comp-egui-desktop; không khởi tạo filmstrip workers/textures. Pure image/thumbnail algorithm nếu dùng chung vẫn GUI-agnostic, có thể unit test offline; không bắt buộc thêm headless thumbnail CLI trong phase này.

## 10. Lifecycle và hiệu năng

First main image không phụ thuộc filmstrip. OFF không còn pending work mới; đang chạy có thể hoàn tất cooperative cancellation hoặc bỏ kết quả. ON/OFF repeated không tạo runtime/pool mới liên tục; no GUI busy polling khi idle. Shutdown: stop intake, clear queued jobs, cancel tokens, disconnect result delivery an toàn, stop noncritical disk writes, bảo toàn config/critical data, dùng lifecycle hiện có. Xác minh process exit thực tế, không chỉ window hidden. Không dùng process::exit để che worker leak; nếu non-interruptible decode làm trễ exit, ghi blocker, đo và thiết kế mitigation có căn cứ; không tuyên bố timeout future đã dừng thread.

## 11. Checkpoints triển khai

1. Audit + baseline + mapping code reuse; đo first image/scan tách riêng, xác định blocking path và I/O hiện có.
2. Tách foreground image khỏi scan; name-first scanner, lazy metadata, cancellation, stable navigation và explicit-list regression. Test slow fake scanner để chứng minh ảnh chính không chờ enumeration.
3. Adaptive I/O admission và bounded workers; test reservation, total per-volume budget, conservative mode, backpressure, generation và cancellation.
4. Thumbnail generation, dedup, RAM cache; optional persistent cache sau benchmark, không thêm daemon/database. Directional prefetch giới hạn, foreground latest-wins.
5. App-local filmstrip UI, toggle + persistence, virtualization, texture cache, DPI buckets, scroll và selection; integrate Phase 2 styling.
6. Debug bridge, regression headless, lifecycle; test close lúc scan/decode đang chạy.
7. GUI smoke tests, storage benchmark comparison, update docs/AGENTS.md/STATE theo implementation. Mỗi checkpoint build/test trước khi tiếp tục. Không dừng ở skeleton.

## 12. Test matrix và acceptance

- Unit: range math empty/1/large list, fractional scale/resize, stable selection/reorder, cache key/invalidation/eviction, dedup, priority reservation, queue cap, negative cache, cancellation/stale results; fake decoder có delay/barrier để test deterministic race.
- Integration: open one image + folder list, explicit list, click/keyboard/CLI navigation sync, open next rapidly, switch folder while jobs running, toggle OFF while queue full, ON again, corrupt/deleted/renamed file, Unicode names, oversized image, disk cache failure nếu có.
- GUI: real screenshot OFF (canvas expands), ON loading placeholder, ON settled visible thumbnails, selected thumbnail matching main image, scroll jump, resize/fractional DPI + font scale, light/dark. Không dùng screenshot dựng giả. GNOME Wayland/X11, KDE, Windows nơi có môi trường; report not-run rõ nếu không có.
- Performance: folders 1/100/1,000/10,000/100,000 entries (ảnh + non-image; kích thước lớn nếu môi trường cho phép); cold/warm, strip OFF/ON, rapid Next và fast scroll, idle, close during decoding. Đo first main image rendered, input-to-next-frame, first visible thumb, time-to-visible-set ready, startup/exit wall time, CPU/RSS, queue max, RAM/GPU estimated cache bytes, cache hit rate. Record hardware, OS/backend, build profile, dataset, repeat count, median/p95 khi đủ samples. So sánh cùng renderer/decoder/build/hardware. OFF target không regression đáng kể so với baseline (đề xuất review nếu median >10% ngoài noise); ON main image vẫn được ưu tiên, không gate vào all thumbnails; không hứa ms tuyệt đối trước khi đo. Nếu không benchmark được, ghi lý do và không đánh dấu pass.
- Storage matrix: native Windows NTFS trên SSD/HDD nếu có; Linux ext4/Btrfs trên SSD/HDD, NTFS3/NTFS-3G nếu có, USB/NAS tùy thiết bị. Ghi filesystem/driver/mount, physical medium, OS/backend, storage profile và cache state; không suy từ giả lập delay rằng đã benchmark HDD/NTFS thật. Không drop OS caches bằng quyền admin nếu chưa được phép; cold cache chỉ khi điều kiện xác minh được, nếu không ghi rõ approximation. So sánh cùng fixture, hardware, build, cache condition; đo first-image p50/p95, scan duration, first/visible-set thumbnails, navigation under load, peak RSS/estimated texture bytes, exit, per-volume read concurrency, metadata calls. Linux strace (metadata syscall count, không dùng traced run làm latency baseline), iostat/perf nếu có; Windows ProcMon/WPR nếu có. Fake delayed scanner/read/decoder kiểm chứng invariants và race, không thay benchmark thật.
- Storage acceptance: foreground render trước scanner release trong deterministic test; no eager per-entry metadata calls trong name-first mode (ngoại lệ documented backend), no thumbnail reads when OFF/headless, conservative profile chặn background admission trong foreground pending, queue bounded, stable ordering/selection, stale completion không đổi ảnh, no wait for whole queue on shutdown. So sánh ON/OFF cùng baseline; report pass/fail/not-run theo từng OS/storage.
- Dependency: cargo tree -p <headless-package> --edges normal; cargo tree -p <cli-package> --edges normal; kiểm tra không GUI transitively; build/test selected packages, formatter, clippy theo AGENTS. Không lấy `--workspace` build làm bằng chứng cho selective compile. Chạy actual commands phù hợp repo.

Definition of done: real Viewer mở ảnh đúng, filmstrip bật/tắt được và nhớ setting, chỉ tải vùng cần thiết, selection đúng, queue/cache bounded, không làm mất tính năng cũ, không tạo thumbnail work khi hidden/headless, đo startup/shutdown thực tế hoặc ghi blocker, docs và dependency graph cập nhật. Browser/Editor chưa triển khai.

## 13. Báo cáo cuối

Nêu revision, files/crates thay đổi, code reuse, dependency diff, actual CLI/MCP commands, test pass/fail/not-run, screenshots thật, benchmark raw summary, quyết định khác plan và lý do, limitations OS/codec/cancel. Phân biệt đã triển khai và đề xuất. Không tuyên bố cross-platform verified nếu chỉ test một hệ; không push khi chưa được phép.

## 14. Tiêu chí phạm vi và bàn giao

Phase 1 (PLAN v6) và Phase 2 giữ nguyên; bản Phase 3 revision 2 này thay bản Phase 3 cũ, không chạy lại các phase trước. Giữ workspace duy nhất, ba tầng, app-local components; Browser/Editor phát triển sau. Không sửa Photon gốc nếu workspace hiện tại là project tách mới. Các module/tên/profile/worker numbers là gợi ý, ưu tiên mapping implementation thật. Không tuyên bố đã hỗ trợ/benchmark storage hoặc OS chưa kiểm chứng. Nếu cần sửa L1 chỉ để thêm primitive thật sự dùng chung, chứng minh bằng audit, test dependency closure; không nhét thumbnail policy vào framework. Disk cache persistent tùy evidence, RAM cache bounded bắt buộc; nếu có cache dùng chung hiện hữu thì reuse version/key policy, không tạo cache thứ hai.

## Tài liệu kỹ thuật tham khảo (kiểm tra API theo version pin trong repo)

- egui ScrollArea: https://docs.rs/egui/latest/egui/containers/scroll_area/struct.ScrollArea.html
- egui Context: https://docs.rs/egui/latest/egui/struct.Context.html
- Tokio spawn_blocking: https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html
