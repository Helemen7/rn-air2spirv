# Metal 4 compute 提交與驗收

本分支讓已通過准入的 rn-m2v 裝置，將一批 Metal 4 命令錄製成可重用的命令頁，再依序交給既有 compute、blit、事件與完成處理路徑。目標是降低主機端重複綁定、配置和提交的成本。這次在 Linux 驗證了記錄、重播、CPU 預期輸出與離線轉譯。**macOS SDK 編譯、離屏 GPU 讀回和真實桌面都仍待驗證。** 沒有調整版本、GPU family、功能旗標或支援機型。

| 項目 | 固定值 |
|---|---|
| 外置適配層 | `Helemen7/rn-air2spirv` 的 `translator(darren)`，0.0.54，`ec8432350cc91ea351e1e028d99460e089de388f` |
| 開發分支 | `codex/rn33-metal4`，只修改 `rn-m2v/` |
| 配套主庫，只供參照 | `darrenintr/RedNavi_navi33@4f980f6dae8f58d52b478f7bcbb07815edea819a` |
| 轉譯器與 runtime | `steelbrain/metal2vulkan@dd023e0effed020921639f3ac2a0729971b63fd1` |
| 目標 | RX 7600、Navi 33、`1002:7480`、GC 11.0.2。保留 RX 7800 XT 的原有路徑 |

## 先在主機重現

在 `rn-m2v/` 執行單一入口。Linux 需要 Bash、支援 C11 與 pthread 的編譯器、ASan 與 UBSan。這個入口不開啟 GPU，也不安裝任何系統元件。

```bash
bash tools/test-metal4.sh
```

- 預設跑核心邊界、固定種子差異測試、並行退休、CPU 成本比較與 ASan／UBSan。若有 Clang，再把 `shaders/copy_word.ll` 編譯成主機機器碼做比對。缺少 Clang 時仍有獨立的 C 參考輸出。
- `RN_M2V_TSAN=1` 另用 ThreadSanitizer 跑配置器、名稱和表格壓力測試。`CC` 選 C 編譯器，`CLANG` 選能讀 LLVM IR 的編譯器。`--portable` 讓 Mac 只走可攜分支。
- 若要在 Linux 重跑全部離線轉譯，指定一份**另外存放**、固定在上述 SHA、沒有未追蹤或忽略檔案的上游 Git 根目錄。另需 Rust、Cargo 相依快取、`timeout`、`prlimit` 和選用的 `spirv-val`。例如在有這些工具的 shell 執行下列命令。

```bash
RN_M2V_TSAN=1 CLANG=clang \
RN_M2V_METAL4_SOURCE=/absolute/path/to/clean-metal2vulkan \
SPIRV_VAL="$(command -v spirv-val)" bash tools/test-metal4.sh
```

這條路徑先組譯兩份自有 LLVM IR，再於 `target/` 下的獨立暫存目錄建立測試專案。只對暫存 manifest 切換上游路徑，使用 `Cargo.lock` 的逐位元組副本。預設 `cargo build --offline --locked`。全新 Cargo 快取可明確加 `RN_M2V_FETCH_LOCKED=1`，僅允許測試專案先做 `cargo fetch --locked`。Linux 轉譯程式上限為 20 秒與 500 MiB 位址空間。未指定 `RN_M2V_METAL4_SOURCE` 會列出略過轉譯，未設 `SPIRV_VAL` 會列出略過外部驗證。此步不編譯 Apple 的 `build.rs`，不載入 Vulkan ICD，不修改 `.upstream/`、上游或現有鎖檔。

影片基本回歸另外執行，涵蓋設定和客戶端准入。

```bash
python3 -I tests/video_policy.py
cc -Wall -Wextra -Werror tests/video_client.c -o /tmp/rn_client && /tmp/rn_client
```

## 從工廠到退休

1. `plugin/device_boundaries.inc` 的六個工廠共用 `metal4_device.inc`。`RedNaviM2VDevice` 直接提供 IMP。`plugin/plugin_ws.m` 在既有條件下註冊衍生自 `MTLIOAccelDevice` 的 `RedNaviMTLDevice`，複用相同 IMP。兩者都經 `-rnHandle` 取得既有裝置，沒有依靠前者的 ivar 佈局。缺少有效 handle、系統早於 macOS 26 或現用 FX 路徑時拒絕。未修改准入、Metal 2/3 工廠、P0、VCN、FX、I/O 或驅動。
2. `plugin/plugin.m` 只在 `residency.inc` 後接入新檔與三個限該翻譯單元的 getter 包裝。`src/abi/resources.rs` 回傳實際的 GPU 位址或資源 ID，`metal4_resources.inc` 登記並原值回傳。既有 `plugin/arguments.inc` 和 `src/abi/arguments.rs` 負責寫入 argument buffer 的 ABI 資料，沒有把任意數字還原成物件的介面。Metal 4 的表格另行解析已登記的名稱，不改舊有編碼。
3. `metal4_commands.h`、`metal4_resources.h`、`metal4_blit.h`、`metal4_waits.h` 是正式 Objective-C 路徑和 Linux 測試共用的 C 實作。`metal4_encoding.inc` 管理命令生命週期，在 dispatch 或 execute 時捕捉每個 slot 的物件、位移與 stride。記錄只有中繼資料，不複製 buffer 或紋理內容。
4. `metal4_queue.inc` 先在裝置鎖內整批檢查，再按陣列順序合入一個 `RedNaviM2VCommandBuffer`。`plugin/plugin.m` 的既有 encoder 透過 `plugin/rn_m2v.h` 進入 `src/abi/encoding.rs`。ICB 使用 `plugin/indirect.inc` 及 `src/abi/indirect.rs`。現有 `residency.inc` 的 `rnCommitted` 與 `rn_declare` 處理間接資源。這裡的一批對應一個原生 Metal 命令物件，runtime 仍可拆分 Vulkan 工作。
5. `plugin/commands.m` 保留原有提交順序、排程、GPU 退休與 IOSurface 發布。`src/abi/commands.rs` 的 `rn_m2v_command_commit_async`、`rn_m2v_command_wait_scheduled`、`rn_m2v_command_wait` 和 `src/abi/events.rs` 的 `rn_m2v_command_event` 承接實際工作。完成後先歸還記錄，再由序列化的 `RNM2VCallbacks` 遞送回饋。沒有新增輪詢 GPU 的 CPU 迴圈。

## 方法、呼叫規約與限制

下表是依 Apple 公開宣告和目前程式核對的 macOS 64 位元呼叫形狀。`@` 代表物件，`Q` 代表 NSUInteger、uint64_t、GPU 位址或 64 位元 mask，`v` 代表 void，`C` 代表 uint8_t，`d` 代表 CFTimeInterval，`^@` 代表物件陣列指標或 NSError 雙指標，`@?` 代表 block。`ID` 是按值傳入的 `MTLResourceID`（一個 64 位元欄位），`Size` 與 `Origin` 各有三個 Q，`Range` 是兩個 Q。省略隱含的 self 與 _cmd。表中「接通」指已接到後端的程式路徑，實際 SDK ABI 由 `tests/metal4_host.m` 在 Mac 驗收。

| 方法 | 回傳與參數 | 接通範圍或拒絕條件 |
|---|---|---|
| `newCommandAllocator` | `@()` | 在合格裝置建立空的 allocator，未通過准入回 nil |
| `newCommandAllocatorWithDescriptor:error:` | `@(@,^@)` | 接受 MTL4CommandAllocatorDescriptor，複製 label。公開 descriptor 沒有大小欄位 |
| `newArgumentTableWithDescriptor:error:` | `@(@,^@)` | 接受 MTL4ArgumentTableDescriptor，檢查三種容量與 supportAttributeStrides。即使 initializeBindings 為 false 也清零 |
| `newCommandBuffer` | `@()` | 獨立於 queue 的可重錄物件，尚未 begin 時不能提交 |
| `newMTL4CommandQueue` | `@()` | 使用同裝置的既有原生 queue，初始化失敗回 nil |
| `newMTL4CommandQueueWithDescriptor:error:` | `@(@,^@)` | 接受 MTL4CommandQueueDescriptor，複製 label，將回饋投遞到指定的 serial feedbackQueue。descriptor 類別錯誤或裝置不合格回 nil 及 NSError |
| `allocatedSize`、`reset` | `Q()`、`v()` | 保留已配置的命令頁供下一輪重用。仍在錄製、封存待提交或未退休時拒絕 reset |
| `setAddress:atIndex:`、`setAddress:attributeStride:atIndex:` | `v(Q,Q)`、`v(Q,Q,Q)` | 只解析本裝置已登記的 buffer。基址和位址皆需 4-byte 對齊，至少剩 4 bytes。動態 stride 要求啟用，接受 32 位值與靜態 stride 哨兵 UINT64_MAX |
| `setTexture:atIndex:`、`setSamplerState:atIndex:` | `v(ID,Q)` | 分種類核對 ID。拒絕 framebuffer-only、memoryless、可別名化及失效資源。地址或 ID 為零會清空對應 slot |
| `setResource:atBufferIndex:` | `v(ID,Q)` | 僅允許以零清空。沒有可靠的非零通用資源 ID 轉換，明確拒絕 |
| `beginCommandBufferWithAllocator:`、`beginCommandBufferWithAllocator:options:` | `v(@)`、`v(@,@)` | 一個 allocator 同時只給一個錄製者。選項只接受未指定 logState。新一輪不繼承上一輪的 residency sets |
| `computeCommandEncoder`、`endEncoding`、`endCommandBuffer` | `@()`、`v()`、`v()` | 依序開啟、關閉 encoder 和封存記錄。可在同一 command buffer 建立多個依序結束的 encoder |
| `setComputePipelineState:`、`setArgumentTable:` | `v(@)` | 既有的同裝置 compute PSO。table 可在綁定後修改，傳 nil 清除選擇。dispatch 和 execute 各自捕捉當下內容 |
| `dispatchThreads:threadsPerThreadgroup:`、`dispatchThreadgroups:threadsPerThreadgroup:` | `v(Size,Size)` | 要求 PSO、非零且可表達的 32 位網格，群組各軸上限 1024、1024、64，乘積不能超過 PSO 上限。轉譯與裝置限制由原後端再檢查 |
| `dispatchThreadgroupsWithIndirectBuffer:threadsPerThreadgroup:` | `v(Q,Size)` | 參數範圍至少 12 bytes，需 4-byte 對齊且 buffer 或其 heap 位於已提交的駐留集中。拒絕另一個 `dispatchThreadsWithIndirectBuffer:`，後端缺少該種網格語意 |
| `executeCommandsInBuffer:withRange:`、`executeCommandsInBuffer:indirectBuffer:` | `v(@,Range)`、`v(@,Q)` | 只走 compute ICB。直接範圍非空且不越界。間接範圍由 GPU 讀取兩個 uint32_t，須對齊且至少剩 8 bytes。見下方駐留限制 |
| `setThreadgroupMemoryLength:atIndex:`、`setImageblockWidth:height:` | `v(Q,Q)` | 16-byte 倍數且不超過裝置上限。imageblock 兩軸為正的二次方，面積最多 1024。專用化後的用量仍由後端判定 |
| `stages`、`commandBuffer` | `Q()`、`@()` | 依實際 dispatch、execute、blit 更新，encoder 結束後不再保有 command buffer |
| `copyFromBuffer:sourceOffset:toBuffer:destinationOffset:size:`、`fillBuffer:range:value:` | `v(@,Q,@,Q,Q)`、`v(@,Range,C)` | 同裝置直接 buffer，檢查有效範圍與 32 位長度。同一 buffer 重疊複製會失敗 |
| buffer → texture、texture → buffer 的 `copyFrom…` 及 options 變體 | `v(@,Q,Q,Q,Size,@,Q,Q,Origin)`、`v(@,Q,Q,Origin,Size,@,Q,Q,Q)`，選項另加 `Q` | 單層二維子區，選項為零。檢查 row、offset、尾列有效範圍，不要求尾列之後還有填充。bytesPerImage 只接受零或 row × height |
| `copyFromTexture:toTexture:`、子區與 sliceCount／levelCount 變體、`generateMipmapsForTexture:` | `v(@,@)`、`v(@,Q,Q,Origin,Size,@,Q,Q,Origin)`、`v(@,Q,Q,@,Q,Q,Q,Q)`、`v(@)` | 紋理格式相同且為不同物件。只接受 2D、單取樣、slice 0、深度 1。支援 R8Unorm、RG8Unorm、RGBA8Unorm／BGRA8Unorm（含 sRGB）和 RGBA16Float。mipmap 至少兩層，濾波精度由後端決定 |
| `barrierAfterEncoderStages:beforeEncoderStages:visibilityOptions:`、`barrierAfterQueueStages:beforeStages:visibilityOptions:`、`barrierAfterStages:beforeQueueStages:visibilityOptions:` | `v(Q,Q,Q)` | Dispatch、Blit、兩者聯集或 All。visibility 只接受 None 或 Device。compute 內採較強的全域屏障，blit 以原生 pass 結束保序 |
| `updateFence:afterEncoderStages:`、`waitForFence:beforeEncoderStages:` | `v(@,Q)` | 同裝置實體 fence。同一 Metal 4 pass 先更新再等同一 fence 會拒絕，內部切換 blit 不解除限制 |
| `useResidencySet:`、`addResidencySet:`、`removeResidencySet:` 及其複數 count 變體 | `v(@)`、`v(^@,Q)` | 每個 queue 或 command buffer 上限各 32 組，批次以 committed 清單去重。只接受同裝置 |
| `signalEvent:value:`、`waitForEvent:value:` | `v(@,Q)` | 同裝置 Event／SharedEvent 時間線。signal 會提交，wait 合併進接下來的工作。最多 32 個未確認的不同事件 |
| `commit:count:`、`commit:count:options:` | `v(^@,Q)`、`v(^@,Q,@)` | 一批 1 到 64 筆。只接受同裝置、互異且已封存的記錄。options 有下述限制 |
| `rnCommit:count:feedback:` | `v(^@,Q,@?)` | rn-m2v 擴充，宣告在 `plugin/metal4_feedback.h`，每批一次回饋 |
| `error`、`GPUStartTime`、`GPUEndTime` | `@()`、`d()`、`d()` | 傳回後端完成資訊，保留原有錯誤。後端沒給時間時可為零，不能當成零延遲 |

### 記憶體、綁定和失敗語意

- 每個 allocator 的命令頁上限為 4 MiB。這是適配層的界線。64 位環境下每頁有 64 筆 40-byte 記錄，連同鏈結為 2,568 bytes。記錄不搬移，可以共用最後一頁的剩餘空間。封存後，另一個 command buffer 可以立即使用同一 allocator。提交後，原物件也能在舊工作退休前重錄。只有所有存活記錄都完成或取消後才能 reset。`allocatedSize` 不含物件、表格、驅動或 VRAM。
- 每張表格最多 31 個 buffer、128 個 texture、16 個 sampler。依 descriptor 實際容量配置。資源第一次回傳位址／ID 時，裝置索引保存弱參照，資源銷毀時移除，最多 65,536 個名稱。名稱登記失敗時暫停解析，以免把遺漏的重疊誤判為唯一命中。表格接收名稱時轉成強參照，錄製後由命令獨立持有。地址只用於範圍檢查及整數相減，從不轉型成主機指標。
- 遺失、重疊、已過期、種類錯誤或超出 descriptor 容量的設定會拋出 `NSInvalidArgumentException`，保留先前有效的 slot。純數字沒有世代或裝置欄位。若在**首次綁定前**舊名稱已被同數值重用，或另一裝置也有相同數值，單憑該數字無法追溯來源。只能按目前裝置、種類及唯一活物件解析。已綁定或錄製的物件不會被重新指向別處。
- 每個索引只快取最近兩個沒有任何重疊的 buffer 區間。插入或刪除即清空。每個 encoder 以表格識別碼、版本與最多 175 個 slot 的位圖去重。版本繞回時停用該表快速路徑。清空、換表、換資源、換 offset 或 stride 都會反映到下一次執行。同個 buffer 移動位置只更新 offset／stride。離開 blit 回到 compute 時，重建 PSO、imageblock、threadgroup memory 及所有有效綁定。
- 呼叫端須序列化同一 command buffer 的錄製。多個 queue 競爭已封存的同一筆記錄時只有一方可以取得。無效批次、重複記錄、未結束的記錄與不可讀的 options 在取走批次前拒絕，原先有效的成員可重新提交。拒絕的 encoder 工作會取消該輪，不能把前綴提交。後端建立命令、重播或排程失敗則走原有的有序完成路徑。重播中途失敗不會提交前半批。已提交的工作即使排程回報錯誤，仍等退休後才歸還記錄。排程後的 GPU 寫入不承諾可回滾。
- `commit:count:options:` 有條件支援。Apple 的 `MTL4CommitOptions` 只公開 `addFeedbackHandler:`。只有物件提供可核對簽名且回傳 block 陣列的 `feedbackHandlers` 存取器時，才複製並依序呼叫。不假定系統一定提供它，不讀私有 ivar，不改 framework 的方法。不可讀時拒絕，呼叫者可以用 `RNM2V4QueueFeedback` 的擴充方法。無回呼的提交以日誌記錄錯誤。
- 同一事件的連續等待合併到最大值。排程還沒確認前，後續命令也會保留依賴，以免第一批未成功排程。序號可防止舊的排程回呼移除新等待。同步重播失敗時保留等待供重試。已知非同步事件錯誤時，該 queue 停止接受新事件並將後續工作報錯，請另建 queue 和正確的依賴。兩條邏輯 queue 不代表有兩條獨立硬體佇列。
- queue 與本批 command buffer 的 `rnCommitted` 清單每個 set 讀一次。每個 compute pass 都宣告當前適用的聯集。普通直接綁定由後端追蹤。ICB 可以繼承 encoder 的 PSO，也可以使用自身的 PSO。已追蹤的 CPU 設定 PSO 全部須位於駐留集，GPU 寫入的其他參照仍由呼叫者確保駐留。ICB PSO 必須支援 `supportIndirectCommandBuffers`，工作種類、資源組合和實際大小由固定 runtime 再檢查。GPU 間接範圍的內容由執行端讀取，超出 ICB 容量時由該版 runtime 截至有效區間。
- render、ML encoder 的建立回 nil。`metal4_unsupported.inc` 保留具型別的拒絕入口，涵蓋張量、加速結構、ICB 複製／重設／最佳化、特殊內容最佳化和時間戳。舊 ICB 複製與重設會在重播期間更動 CPU 端租約，整批失敗時缺少安全復原機制。上游的 ICB 最佳化只查範圍。兩者都不在本路徑開放。計數器、drawable 同步、稀疏映射、資源別名屏障也拒絕。debug group 和 signpost 只接受標記，沒有 GPU 效果。沒有新增 Metal 4 編譯器、光追、張量或 FX 插幀。

### 可核對的語意

- [Apple 的 Metal 4 核心 API](https://developer.apple.com/documentation/metal/understanding-the-metal-4-core-api)、[開始錄製](https://developer.apple.com/documentation/metal/mtl4commandbuffer/begincommandbuffer%28allocator%3A%29) 和 [reset](https://developer.apple.com/documentation/metal/mtl4commandallocator/reset%28%29) 說明 allocator 的重用與回收時點。
- [設定 argument table](https://developer.apple.com/documentation/metal/mtl4computecommandencoder/setargumenttable%28_%3A%29)、[descriptor](https://developer.apple.com/documentation/metal/mtl4argumenttabledescriptor) 與 [ICB 間接範圍](https://developer.apple.com/documentation/metal/mtl4computecommandencoder/executecommands%28buffer%3Aindirectbuffer%3A%29) 說明 slot、快照與駐留義務。
- 固定上游 `crates/metal2vulkan-runtime/src/` 的 `encoder.rs`、`blit.rs`、`command.rs`、`command_dispatch.rs`、`pipeline.rs` 分別定義 offset 與 stride、pass 排序、事件排程、ICB 執行和 shader 變體。升級上游時需重新核對這些假設。

## 本輪證據

| 層級 | 實跑狀態 | 可以得出的結論 |
|---|---|---|
| Linux 模擬與離線轉譯 | 通過下列測試 | 可攜核心、CPU 重播、離線 shader 結構與產生的 SPIR-V 已驗證 |
| macOS 主機，無 GPU | 尚未編譯或執行 | Linux 沒有 xcrun、Metal、Foundation 或 IOSurface。已對照公開宣告並檢查原始碼語法，實際 ABI 仍須在 Mac 跑 |
| 離屏 GPU | 未啟動 | 已備妥輸出與保護值比對程式，沒有新 GPU 正確性或耗時數據 |
| 真實桌面 | 未啟動 | 沒有 WindowServer 有效畫面、複製量、等待時間或 FPS 的新數據 |

交接時的 macOS `make test` 屬於基線。當時未設 `SPIRV_VAL`，RADV 探測在指定位置找不到 ICD。本輪另用 Linux SPIRV-Tools 驗證下面四個離線模組，沒有探測硬體。此前的 30 協定、760 組、557 selector、0 ABI 錯配是呼叫形狀統計。253 筆 encoder 邊界與 227/227 runtime 無效輸入也不能換算成功能支援率。

### 正確性與壓力

- Linux x86-64，GCC 14.2、Clang 22.1.8、Rust 1.98 和 SPIRV-Tools 2025.1。`tests/metal4_core.c` 驗證 5,000 次 reset、65,536 個名稱、64 筆批次、4,193,544 / 4,194,304 bytes 的命令頁上限、跨裝置拒絕及失敗復原。1,026 次等待合為兩個依賴，還檢查較舊的排程回呼、容量和序號耗盡。
- `tests/metal4_stress.c` 的種子為 `0x760033`。40,000 次異動中有 240,000 次查詢與線性掃描比對，24,576 次 dispatch 與獨立 slot 模型比對，16,384 次並行退休。ASan、UBSan 跑核心與壓力測試及 C 參考輸出，TSan 跑壓力測試。
- `tests/metal4_fixture.c` 的 C 參考與以 Clang 直接編譯的 `copy_word.ll` 均得到 `a5a51234 c0de5678 76000033`，保護字 `feedface` 不變。ICB CPU 模型確認 execute 快照、晚讀範圍資料及前後保護字。這裡不執行 SPIR-V。
- `tests/metal4_translate.rs` 使用上游的 `amd-780m-radv.json` 靜態描述，不代表 RX 7600 的硬體能力。`copy_word` 為 286 words，buffer 0 讀、1 寫各 4 bytes。自有 `tests/metal4_sample.ll` 的 `sample_rgba` 為 930 words，texture 3、sampler 2、buffer 0 寫 16 bytes。`copy_word` 的 ICB 變體為 985 words，核對 IndirectRecords 和 IndirectLayout。上游 RangeDispatches 為 578 words。四者皆通過 `spirv-val --target-env vulkan1.3 --scalar-block-layout -`。
- 兩項 `video_*` 基本回歸通過，只證明原設定與准入檢查未被破壞。

### CPU 比較

`tests/metal4_bench.c` 模擬舊式顯式設定、只合批重用命令頁、合批加差異綁定。三者用相同的 C 記錄格式和重播檢查，未載入實際 Metal 2/3 驅動。每輪預熱 32 批，再跑 2,000 批，每批 8 筆記錄，每筆 64 次 dispatch，每 16 次切換輸出。各模式都核對每輪 1,024,000 次 dispatch。下表的計數為單輪，時間為 9 輪輪換順序後，各輪分位數的中位數。主機共用 CPU 會造成抖動。

| 模式 | 預熱後命令頁配置次數 | 綁定次數 | 每批取得提交權次數 | 命令頁峰值 B | p50 / p95 / p99，ns 每批 | 各輪 p99 範圍，ns |
|---|---:|---:|---:|---:|---:|---:|
| explicit | 96,000 | 4,096,000 | 8 | 123,264 | 36,160 / 78,974 / 155,017 | 142,226–170,368 |
| batch | 0 | 4,096,000 | 1 | 105,288 | 34,844 / 73,571 / 147,978 | 115,701–214,787 |
| batch+diff | 0 | 112,000 | 1 | 25,680 | 8,700 / 9,120 / 58,964 | 40,987–76,708 |

`pageAlloc` 只數錄製命令頁的 malloc，`peakPageB` 只數峰值保留命令頁。時間涵蓋記錄、取得提交權、CPU 重播比對、退休和 reset／銷毀，排除 Objective-C、驅動、GPU 和呈現。只合批的尾延遲區間重疊，不能單憑合批推定延遲改善。移動同一個 buffer 的 4,096 次綁定另測到 1 次完整綁定加 4,095 次 offset 更新，命令持有的參照從 4,096 降為 1。四段紋理傳輸間的三個屏障採用 blit 結束排序後，空 compute pass 從 3 降為 0，記錄從 21 筆降為 12 筆，四次傳輸皆保留。

`tests/metal4_lookup.c` 可獨立對照本分支的索引優化前後。每個樣本 262,144 次查詢，取 9 輪中位數。4,096 個 buffer 時，GCC 的交替／隨機查址由 16.01／94.32 降為 2.65／48.47 ns，Clang 由 16.78／92.85 降為 2.16／35.75 ns。這裡只測 C 索引，未計入物件查找和鎖。以下重現命令使用本輪綁定的 CPU 2，其他機器可改用允許的核心或省略 taskset。`f4a0fcc` 是本分支優化前的中間提交，單獨套用平面 patch 時可省略舊版比較。

```bash
work=$(mktemp -d)
flags=(-std=c11 -O2 -pthread -pedantic -Wall -Wextra -Werror)
cc "${flags[@]}" -Iplugin tests/metal4_bench.c -o "$work/bench"
taskset -c 2 "$work/bench"
git show f4a0fcc:rn-m2v/plugin/metal4_resources.h > "$work/metal4_resources.h"
for compiler in cc clang
do
    for headers in "$work" plugin
    do
        "$compiler" "${flags[@]}" -I"$headers" tests/metal4_lookup.c -o "$work/lookup"
        taskset -c 2 "$work/lookup"
    done
done
```

## Mac 驗收順序

### 無硬體主機測試

在配套版本上使用真正的 macOS 26 或更新版本 SDK、Rust 和已備妥的相依快取。已有乾淨固定快照可略過 prepare。`SPIRV_VAL` 可以另設為本機工具的絕對路徑。以下假設兩個 repo 是同層目錄，請按實際名稱調整主庫目錄。

```bash
cd /path/to/rn-air2spirv/rn-m2v
python3 -I tools/upstream.py prepare --source /path/to/metal2vulkan
python3 -I tools/upstream.py check

cd /path/to/RedNavi_navi33
make test RN_M2V_DIR="$(cd ../rn-air2spirv/rn-m2v && pwd)"

cd ../rn-air2spirv/rn-m2v
bash tools/test-metal4.sh
```

新增入口在 Mac 上重跑可攜測試和 `cargo test --offline --locked --test metal4_translate`，再用真實框架、現有 adapter 與記錄用的測試 encoder 執行 `tests/metal4_host.m`。`standalone` 檢查獨立類別，`registered` 以既有 probe 名稱核對已註冊類別的六組 IMP 和 ABI。兩者都不建立硬體裝置。測試替身提供身分識別值，不能把這些值交給 Rust。驗收應核對下列項目。

- macOS 能完整編譯並通過兩種 host 模式，六個工廠與七份 Metal 4 協定的方法簽名符合實際 SDK。回報 options 存取器可用性，若走擴充路徑，記下部分支援的限制。
- 測試記錄中可看見綁定重設、命令順序、共同駐留清單只讀一次、ICB 缺少駐留時拒絕、呼叫端提早釋放且清空 slot 後命令仍持有資源到退休、兩條 queue 競爭同一命令時只提交一次，以及中途失敗時沒有部分提交。
- 用 gate 延遲排程和退休，確認仍有命令時 reset 被拒絕、重錄不會改寫舊命令、完成只回饋一次且依序送到指定 queue。排程未確認時後一批會重帶等待。
- `tools/test-metal4.sh` 只會**建置**離屏 probe 和兩個 bitcode 檔案，並印出新的 `target/metal4-offscreen.*` 目錄，不會啟動 probe。

### 離屏 GPU 與真實桌面分開判定

只在另行核准的離屏環境，以相同原始碼建好的獨立測試 bundle、可用 ICD 和復原路徑做下一層驗收。本輪未執行。使用上一節輸出的實際目錄。以下命令會存取 GPU，不屬於主機測試。

```bash
probe=/absolute/path/to/target/metal4-offscreen.XXXXXXXX
bundle=/absolute/path/to/RedNaviM2VDriver.bundle
"$probe/rn_m2v_plugin_test" --offscreen "$bundle" "$probe"
"$probe/rn_m2v_plugin_test" --offscreen "$bundle" "$probe" --stress
```

- 逐字比較舊路徑兩次提交與 Metal 4 同批兩筆記錄。第一輪須為 `a5a51234 c0de5678 76000033 feedface`。壓力模式每次改變輸入，交替先後次序，排除 8 組暖機後量 128 組 CPU 開始編碼至完成的 p50／p99。時間包含 GPU 等待及回饋，不能和 Linux 的 CPU 數字相除。
- 驗證 compute → copy／fill → compute 的依賴、兩條 queue 藉事件連接的間接 dispatch、`sample_rgba` 的紅／綠／白與保護值、含列填充的上傳／mipmap／複製／讀回，以及兩種 ICB 範圍選擇。任一錯誤、逾時或保護值改動都算失敗。
- 真實桌面須另行確認實際載入版本和使用者程式確實呼叫 Metal 4。用相同解析度、更新率、工作負載及量測區間比對已確認的新畫面、被取代的顯示請求、`shared_copy`、`managed_in`、排隊時間與尾延遲。沒有這一層證據，不能推論有效畫面率。
- 不修改主庫、舊 RedNaviMTL、開機設定、簽章或系統驅動。保留 AMFIAnchor。外置 LGPL 轉譯器與 BSD-3 clean-room 主庫分離。
