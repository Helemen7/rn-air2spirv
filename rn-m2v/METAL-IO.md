# 外置 rn-m2v 的 Metal I/O

此變更限於外置 LGPL 轉譯器的 `rn-m2v/`，以 0.0.54 為起點。目標是讓應用程式在准入後，用 Metal I/O 從未壓縮的本機檔案載入記憶體、緩衝區及一般色彩紋理。沒有增加硬體能力宣告，也沒有改動顯示、Metal 4、影片准入、舊後端或主庫。

在本目錄執行 **`bash tools/test-io.sh`**。Linux 會跑可攜核心、ASan、UBSan 及固定工作量測試。可用 `RN_IO_TSAN=1` 加跑佇列的 ThreadSanitizer。Mac 另需已建置的離線 runtime，會編譯並執行主機測試，只編譯離屏驗收程式。詳細步驟見下方。

## 可重跑的呼叫清單

在 `rn-m2v/` 執行。預設只讀本地原始碼，無需連網或開啟裝置。

```sh
python3 -I tests/io_inventory.py
python3 -I tools/io-inventory.py > /tmp/rn-calls.tsv
# 可選，在 Mac 加入同一版的主機報告和公開協定表
python3 -I tools/io-inventory.py --reference /path/to/Reference > /tmp/rn-mac-calls.tsv
```

工具依 `tests/metal_coverage.m` 的類別映射，掃描 `plugin/plugin.m`、其引入的 .inc、`plugin/commands.m`，再對照 `tests/registration.m` 的公開及 SPI 選取項目和 `tests/io_evidence.tsv` 的人工核對測例。每一列是一項線索，可能包含輔助方法。原始碼掃描會漏掉部分巨集及動態產生的方法，不能據此宣稱缺少 selector。可重複使用 `--reference` 合併同一版不同目錄的報告，後者優先。也可加 `--protocols FILE.tsv`，欄名使用 `protocol`、`selector`，其他欄位可保留。TSV 僅提供協定名稱與 selector 線索。呼叫規約的判定沿用 Mac 測試的 `abiMatch`，原始編碼與 JSON 不進 Git。

- `source-only` 表示找到方法。未比對原生呼叫規約時 `abi` 為 `unverified`。只有註冊測例或呼叫規約證據的列標 `abi-only`。`inherited` 會用 `dispatch` 區分掃描到的父類別方法與 SDK 報告的實際 owner。`property` 是屬性宣告提示，`standalone+registered-copy` 指明裝置方法的註冊方式。只有 SDK 報告能確認 `match` 或 `abi-mismatch`。缺少足夠線索的列為 `unresolved`。
- `refused` 表示明確拒絕或固定回傳 nil。另列 `encoder-boundaries.json` 的錯誤與空操作，`runtime-entries.json` 的 C 入口僅列 `invalid-input-only`。缺少報告時，測試路徑僅指向可重跑的原始碼。0.0.54 的 30 協定、760 配對、557 不同 selector、0 ABI 錯配、253 邊界案例及 227 個 C 入口皆不可換算成功能支援率。
- `partial` 有範圍限制，`positive-case` 已有主機正例，`device-case` 有待實機的程式。這些標記只說明測例存在。實際執行結果要另記版本與平台。`verify` 指下一層驗證，不代表已通過。同一 selector 可同時有成功與拒絕案例。

### 選擇範圍

| 路徑 | 取證位置 | 優先核對 |
|---|---|---|
| WindowServer、Core Animation | `tests/display.m`、`plugin/ws_compositor.m`、`tests/library.m` | IOSurface 發布、排程、回呼、QuartzCore 函式。主機替身無法驗證畫面 |
| Core Image、MPS | `tests/registration.m`、`tests/host.m`、`tests/library.m`、`plugin/test.m` | 共用 compute、紋理、編碼器 SPI 與 MPSImage 解析。Core Image 仍缺端到端測例 |
| VideoToolbox | `plugin/plugin_ws.m`、`tests/video_policy.py`、`tests/video_client.c`、`tests/video_and_metal.m` | 保留程序准入，分開測試解碼與 Metal 載入次序 |
| 遊戲資產載入 | `plugin/device_boundaries.inc`、`tests/device_checks.inc`、[MTLIOCommandBuffer](https://developer.apple.com/documentation/metal/mtliocommandbuffer) | 基準三個未壓縮入口都拒絕，先補檔案、主機記憶體、buffer、texture 和完成語意 |

這是依可重現缺口排出的工作次序。沒有呼叫追蹤，無從推論使用頻率。顯示與 Metal 4 的入口由各自分支維護。

`RedNaviM2VDevice` 是單獨裝載路徑。`plugin/plugin_ws.m` 的 `register_device` 在准入後才建立 `RedNaviMTLDevice`，從前者複製方法到 `MTLIOAccelDevice` 子類。註冊類別的 `rnHandle` 來自關聯 owner。因此 I/O 方法只能透過 getter 存取 runtime，不可假設兩者有相同的 ivar。未初始化、拒絕准入和註冊 metadata 要分開測試。

## 資料流與界線

### 裝置和檔案

- `plugin/device_boundaries.inc` 只改三個 I/O 方法的內容。兩個 `newIOHandle…` 舊名稱繼續委派給 `newIOFileHandle…`。`plugin/plugin.m` 在 `arguments.inc` 後引入一次 `io_metal.inc`。開檔與建立佇列都先確認 `rnHandle`。裝置沒有通過既有的初始化時，工廠回傳 nil 與 `MTLIOErrorDomain` 的錯誤。
- `plugin/io_transfer.h` 要求絕對路徑，用 `stat` 與開啟後的 `fstat` 檢查一般檔案，macOS 再檢查 `MNT_LOCAL`。拒絕其他 URL scheme、非本機 host、內嵌 NUL、目錄、FIFO 與特殊檔。只讀描述符有 `O_CLOEXEC`，由 handle 在釋放時關閉。使用 `pread`，不同命令可共用檔案而不改變 seek 位置。
- `plugin/io_load.h` 預檢整組命令。檢查 64 位檔案範圍及整數溢位，目的端以減法驗證範圍。已知 EOF 或後面的無效命令會在第一筆寫入前失敗。零長度 bytes 或 buffer 在有效偏移可不讀取。紋理各維度必須非零。
- 每次讀取最多 1 MiB，`EINTR` 重試，短讀續接，尚未讀完就遇到 EOF 回傳 `ENODATA`。若檔案在預檢後被截短，或執行中發生取消、裝置失敗，已寫入的前綴及已提交的上傳可能保留。**沒有交易式回滾**。應用程式須確認完成狀態後再使用結果。

### 目的資源

| 目的端 | 採用的路徑 | 需滿足的條件 |
|---|---|---|
| `loadBytes` | 直接讀入呼叫者範圍 | Mac 用 `rn_host_range_writable` 檢查整段 VM，呼叫端保持有效可讀寫至完成 |
| Shared、Managed buffer | 直接讀到 `rn_m2v_buffer_contents`，回報實際修改的範圍 | 同一裝置、有效 handle、可寫且未超出公開長度。此版 `src/abi/resources.rs` 將兩者配置在 Shared 記憶體 |
| Private buffer | Shared 暫存區加 `rn_m2v_blit_copy_buffer_to_buffer` | 不取 Private 的 CPU 映射，不用 GPU 位址作指標 |
| 合格的 Shared、Managed、Private texture | Shared 暫存區加 `rn_m2v_blit_copy_buffer_to_texture` | 僅接受 `rn_io_texel` 列出的未壓縮色彩格式、單樣本，且同一裝置、合法 mip、slice 與三維範圍 |

紋理支援 1D、2D、陣列、立方體與立方體陣列、3D 的區域計算。立方體以面為 slice，3D 用 z 和 depth，slice 必須為 0。依 mip 縮小各維度，最小為 1。最小列寬為寬度乘 texel 大小。跨影像的最小距離只算到最後一列的有效尾端，最後一張影像也不要求尾端填充。單列可省略列距，單張影像可省略影像間距。

命令只接受本適配層的實際資源類別。拒絕異裝置、空 handle、Memoryless、受保護、可清除或可別名的資源，也排除 heap、IOSurface、緩衝區紋理、紋理 view、framebuffer-only、稀疏、多重取樣、壓縮與未列入白名單的格式。兩個帶 `compressionMethod:` 的開檔入口及 `copyStatusToBuffer:offset:` 明確報錯。狀態請以 `status`、`error` 和完成回呼取得，未假設 GPU 端狀態欄位的寬度或寫入時點。

### 批次、記憶體與同步

- 同一檔案、同一目的 buffer，來源與目的偏移都連續時才合併。紋理合併限同一子資源、相同 x、z、寬度及明確相同的列距，深度為一、未指定影像間距且 y 與檔案範圍恰好銜接。保留參照的命令可在編碼階段減少重複的物件與參數。執行時另依已解析的 handle 和配置檢查。原始指標不跨請求合併。所有合併都停在 barrier 或事件前。
- `plugin/io_upload.h` 直接把檔案讀進 Shared 暫存區。可由 blit 跳過、且額外資料至多為有效大小四分之一的列或影像填充可一起讀，3D 影像符合條件時可一次傳多個 z。其他列距逐列讀入緊密排列的暫存區。超過 1 MiB 的列沿 texel 邊界拆分。
- 每條執行路徑延遲配置至多兩塊 1 MiB 的暫存區，每批至多 64 次複製。序列佇列上限 2 MiB，併行佇列上限 4 MiB。`maxCommandsInFlight` 會進一步限縮執行寬度、暫存塊或批次大小。這些上限僅計適配層使用的暫存資料，不含命令記錄、目的資源、runtime 內部配置及作業系統快取。
- `plugin/io_scratch.h` 支援 [MTLIOScratchBufferAllocator](https://developer.apple.com/documentation/metal/mtlioscratchbufferallocator)。配置器須交付同裝置、容量足夠、可寫的 Shared buffer。回傳 nil 取消該命令。會排除與該命令目的範圍相交的映射和同一佇列已借出的重疊範圍。每次借用至多用前 1 MiB，配置器本身可能配置更多。借用物件和底層 buffer 一起保活，至相關上傳完成才歸還。跨佇列的配置器必須提供互斥的有效借用。
- `rn_m2v_command_commit_async` 提交後可填另一塊，重用前或遇到 barrier、事件、結束、失敗時僅等待本身的提交。這條路徑沒有呼叫全裝置 `wait_idle`。一般佇列與 I/O 佇列間須以事件或完成通知明確排序。不要與其他工作同時寫入同一區域，完成前也不要解除映射或改變可清除狀態。

### 命令生命週期

`plugin/io_queue.h` 使用 pthread mutex、條件變數與原子取消旗標。生產環境用 GCD 非同步排程，依描述符選擇 QoS，Linux 測試用 pthread。每筆命令內依編碼順序處理，允許讀取和已提交的上傳重疊。併行佇列至多同時跑兩筆命令。這是有限併行的實作，沒有模擬硬體 I/O 優先權。

1. `enqueue` 預約位置，`commit` 若未預約就自動加入。倒序提交仍尊重預約。未提交物件析構時撤回預約並傳遞其前面的 barrier。非零 `maxCommandBufferCount` 已滿時，新預約於提交後以 `EAGAIN` 完成，不阻塞呼叫端。原本的失敗不會被取消或後續錯誤蓋掉。
2. 一般命令保留檔案與目的端直到處理完回呼。`commandBufferWithUnretainedReferences` 排隊時只持有弱參照，執行前統一確認並在使用期間保活。已消失的物件會使預檢失敗。原始指標的生命週期由呼叫端負責。
3. `addBarrier` 等待此命令先前上傳完成。`enqueueBarrier` 使後續命令等到所有先前命令都結束執行。若需依賴先前工作成功才發布，將載入與訊號放在同一筆命令並檢查完成狀態。跨命令的 barrier 只保證順序。
4. `signalEvent:value:` 等先前提交成功後，才提升同裝置的本機 `RNM2VSharedEvent`。`waitForEvent:value:` 在 runtime 內等待，最長每 10 ms 檢查取消。逾時可把併行執行位置讓給同一 barrier 內已提交的工作，從等待點繼續，不重讀先前資料。固定 runtime 用同一個 false 表示逾時及失敗，提前失敗以 `EIO` 處理。拒絕其他事件和跨裝置事件。序列佇列或 barrier 前面的等待不可依賴其後的訊號。未送達的訊號需由呼叫端取消等待。
5. `tryCancel` 是合作式取消。已提交的工作須完成才可釋放資源，若只剩最後的提交，取消可能來不及生效。狀態依序為 Pending 和唯一的 Complete、Cancelled 或 Error。僅 Error 帶 `NSError`，底層 POSIX 錯誤保存在 `NSUnderlyingErrorKey`。失敗或取消未執行到的訊號不會送出。
6. 完成時先公布狀態、歸還執行位置，在鎖外依序呼叫 handler。外部 `waitUntilCompleted` 等最後一個 handler 返回。回呼自等或形成實際循環時，閉合循環的等待只等到結果公布。回呼可提交並等待下一筆命令。執行端最後歸還命令持有權，可連帶釋放佇列、檔案和裝置。

Apple 的公開行為參考 [MTLIOCommandQueueDescriptor](https://developer.apple.com/documentation/metal/mtliocommandqueuedescriptor)、[MTLIOCommandQueue](https://developer.apple.com/documentation/metal/mtliocommandqueue)、[MTLIOCommandBuffer](https://developer.apple.com/documentation/metal/mtliocommandbuffer) 與 [WWDC22 的資源載入說明](https://developer.apple.com/videos/play/wwdc2022/10104/)。實際上傳與事件經由現有 `src/abi/{resources,commands,encoding,events}.rs`，沒有加入另一套 GPU API。

## 可查核的正例與反例

可攜測例使用產品路徑的 C 標頭與真實暫存檔。`tests/io_runtime.h` 符合現有 C 介面，在等待時才做 CPU 複製，以暴露太早重用暫存區或通知完成的錯誤。它不能證明 GPU、macOS VM 或 SDK 行為。下表的 Mac 欄均為測例位置，需要在 Mac 執行。

| 呼叫 | Linux 可驗的部分 | macOS 測例 |
|---|---|---|
| `newIOFileHandleWithURL:error:`、`newIOHandleWithURL:error:` | `io_transfer.c` 的 `fixture`、`file_edges` 檢查一般檔、刪除名稱後仍能讀、4 GiB 以上偏移、截短 | `io_host.m` 的 `factoryTests`、`loads` 用兩種名稱開檔，拒絕遠端、假物件、壓縮和無裝置 |
| `newIOCommandQueueWithDescriptor:error:`、`commandBuffer`、`commandBufferWithUnretainedReferences` | `io_queue.c` 的 `order`、`rejection`、`drop_last_owner` | `newQueue`、`failures`、`lifetime` 驗證描述符快照、弱參照消失與裝置保活 |
| `loadBytes:size:sourceHandle:sourceHandleOffset:` | `raw_bytes`、`file_edges` 檢查短讀、EINTR、前後哨兵、唯讀頁面邊界 | `loads`、`failures` 以真實 VM 檢查跨頁範圍與原始位元組 |
| `loadBuffer:offset:size:sourceHandle:sourceHandleOffset:` | `buffers`、`grouping`、`faults` 核對偏移、三種模式、修改範圍、延遲上傳與復原 | `loads`、`allocatorTest` 及 `io_offscreen.m` 的 Private 回讀 |
| `loadTexture:slice:level:size:sourceBytesPerRow:sourceBytesPerImage:destinationOrigin:sourceHandle:sourceHandleOffset:` | `textures`、`strips` 的 280 組配置及額外跨批次 3D、逐列合併和 EOF 反例，`spans` 另用 128 位運算比對 32,768 組範圍，`wide_rows` 檢查跨 1 MiB 的單列 | `textureLoad`、`loads` 及 `io_offscreen.m` 的 mip 1、slice 1、非零 origin 與列尾哨兵 |
| `enqueue`、`commit`、`addBarrier`、`enqueueBarrier` | `order`、`barriers`、`faults` 的反序提交、丟棄預約、獨立佇列與提交數 | `loads`、`failures`、離屏初始化先於區域更新 |
| `tryCancel`、`waitUntilCompleted`、`status`、`error`、`addCompletedHandler:` | `cancellation`、`callbacks`、`competing_commits`、`stress` 的取消時機、回呼循環、八方提交競爭、576 筆排程 | `finish`、`loads`、`failures`、`lifetime` 的首錯、回呼重入與釋放 |
| `signalEvent:value:`、`waitForEvent:value:` | `events`、`timelines`、`saturated` 覆蓋失敗不發訊、兩筆都在等待、取消和 barrier | `eventWaiters`、`loads` 與離屏一般 Metal 佇列等候 I/O 訊號 |
| 描述符 `scratchBufferAllocator` | `scratch`、`scratch_lanes` 驗證缺 1 byte、借用重疊 1 byte、拒絕及歸還 | `allocatorTest` 的成功、nil 取消、異裝置和解構計數 |
| 三種物件的 `label`、`setLabel:`，命令的 `pushDebugGroup:`、`popDebugGroup` | 無 ObjC 執行證據 | `loads` 檢查複製標籤，`failures` 檢查群組名稱留在首錯中 |

### 固定工作量

`tests/io_bench.c` 每條路徑使用同一個 16 MiB 暫存檔，暖機兩次，再取九次中位數。每次在計時外重置輸出並逐位元組比對。計時涵蓋核心預檢、實際讀取和替身複製，排除 ObjC 編碼、GCD 排程和 Mac 的 VM 查詢。依 `CLOCK_MONOTONIC` 報告 MiB/s，依 `CLOCK_PROCESS_CPUTIME_ID` 報告 CPU 毫秒。

- `pread` 計算定位讀取嘗試。`CPU_copy` 計算適配層或對照實驗另做的有效資料複製，排除核心讀檔和元資料。`sim_blit` 是替身在 CPU 搬運的上傳量。兩欄皆為 bytes。
- `peak_stage` 是單一路徑的暫存區峰值 bytes。`waits` 是等待自己提交命令的次數，並不量測實際阻塞時長。測量輪另檢查無新增暫存配置。
- `copy-control` 手動加上一塊 1 MiB 暫存區和一次資料複製。0.0.54 原本拒絕入口，沒有可用的 Metal I/O 吞吐基準。`Shared-4KiB` 與 `RGBA8-rows` 各編碼 4,096 個相鄰請求，`RGBA8-3D` 使用 128 × 128 × 256。這些數據只能說明 Linux 暖快取與測試替身的工作量，無法預測 SSD、GPU 或桌面幀率。

## 重現與 Mac 驗收

### 1. Linux 模擬

在 `rn-air2spirv/rn-m2v/`。第一行是單一測試命令。第二行選擇加跑 TSan 並匯出清單。最後兩行是原有影片政策和客戶端准入回歸，不能作為新 API 的成功證明。

```sh
bash tools/test-io.sh
RN_IO_TSAN=1 RN_IO_CALLS=/tmp/rn-io.tsv bash tools/test-io.sh
python3 -I tests/video_policy.py
cc -Wall -Wextra -Werror tests/video_client.c -o /tmp/rn_client && /tmp/rn_client
```

### 2. macOS 主機，無 GPU

先依 [README.md](README.md) 準備目前鎖定的 `steelbrain/metal2vulkan@dd023e0effed020921639f3ac2a0729971b63fd1` 和離線 Cargo 快取。已經有正確快照時只需 `check`。本流程需要與原專案相符的 Apple SDK、xcrun、Apple frameworks 和 Rust 工具鏈。

```sh
# 從 rn-air2spirv/rn-m2v/ 開始，source 指向已含指定 commit 的本機 Git 庫
python3 -I tools/upstream.py prepare --source /path/to/metal2vulkan
python3 -I tools/upstream.py check

# 在相鄰的主庫根目錄
cd ../../RedNavi_navi33
make test RN_M2V_DIR="$(cd ../rn-air2spirv/rn-m2v && pwd)"

cd ../rn-air2spirv/rn-m2v
RN_IO_CALLS=/tmp/rn-mac-io.tsv bash tools/test-io.sh
```

- 主庫若使用別的目標目錄，將 `RN_IO_RUNTIME` 設為相同 checkout 所建置的 `debug/librn_m2v.dylib` 絕對路徑。預設在 `${CARGO_TARGET_DIR:-$PWD/target}/debug/` 尋找。需要時在本目錄執行 `cargo build --offline --locked --lib`。
- `tests/io_host.m` 與實際的 `plugin.m`、`plugin_ws.m`、`commands.m` 和 `display.m` 同時編譯。第一個程序檢查拒絕准入與未註冊狀態，再透過測試專用的裝置子類與 C 替身檢查真實 ObjC 路徑。第二個程序使用既有的 `rn_m2v_ws_probe` 名稱核對註冊類別、兩套裝置方法 IMP、I/O 協定的必要及選用方法編碼。它也把註冊類別上的五個方法裝到不同布局的測試接收者，檢查讀取結果及執行前失去 runtime 的錯誤。兩者都不實例化系統加速器或開啟 ICD。原 30 個協定的分母維持不變。
- 可加 `RN_IO_REFERENCE=/path/to/Reference` 合併既有報告。建議使用同版 `tools/check.sh` 產出的三份 JSON。請把輸出 TSV 放在 checkout 外，勿提交 SDK 編碼或原始報告。

### 3. 離屏 GPU，獨立驗收

`tests/io_offscreen.m` 須另經授權，在具備安全復原條件的 Mac 上才可實際執行。`tools/test-io.sh` 僅編譯它，絕不啟動。程式須使用 `rn_m2v_plugin_test` 名稱、明確的 `--offscreen` 及既有離屏 `RedNaviM2VDriver.bundle` 的絕對路徑。不可使用桌面 bundle。驗收時比對讀回的全部 Private buffer、Shared buffer、非零 origin 的紋理、未覆寫區域與列尾哨兵，並檢查一般 Metal 命令在收到 I/O shared event 後才取用資料。

### 4. 真實桌面

這組測試不接觸桌面、遊戲、EFI、簽章或驅動安裝。離屏回讀即使通過，也不能證明 WindowServer、Core Animation、Core Image、MPS、VideoToolbox 的整體相容性或有效畫面數。RX 7600 與 RX 7800 XT 的實際表現仍需分開驗收。本變更不調整 AMFIAnchor、開機參數或 `supportsFamily:`。
