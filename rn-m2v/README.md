# rn-m2v：RedNavi 的外置 Metal 適配層

**RX 7600 已在原始 Mac Blue 桌面上確認 0.0.52 的大型 x420 快取重用。** 0.0.63 已在離屏測試中驗證像素、單一平面寫入及壓力解除後的重新匯入。可用 `RNMetalSourceSHA256` 識別建置來源，並檢查執行檔是否匯入 `rn_m2v_texture_import_planes`。此處的建置和離線驗證不安裝驅動、不改 EFI，也不重啟服務。原有 `stage/` 屬舊產物。

## 0.0.65 模擬器測試版

預設關閉模擬器的裝置註冊。從 RedNavi 目錄建置選用版，沿用正式簽章流程。以下命令只在建置目錄建立候選版本。

```sh
RN_M2V_DCN_TARGETS=1 RN_M2V_INTEGRATED_FX=1 RN_M2V_USER_ICONS=1 RN_M2V_SIMULATOR=1 \
  bash tools/rn_m2v_build.sh "$HOME/rn-air2spirv/rn-m2v" "$PWD/build/sim-perf/simulator" 1
```

Xcode 26.5／iOS 26.5 的 0.0.63 初版僅確認主機端 `SimRenderServer` 可以使用 RX 7600。App 回報 `No Metal device`。撤回的 0.0.63 偵測實驗則在啟動時引發七次 `backboardd` 中止。模擬器內的 Metal 日誌全部指向 `-[RedNaviM2VLibrary setOverrideTriple:]`。同一版本號可能對應不同建置，應核對 `RNMetalSourceSHA256` 與載入映像 UUID。

0.0.65 在函式庫物件保存模擬器傳入的目標字串，直接轉譯時保留原有 AIR。加入繪圖指令解碼器使用的裁剪、填充、取樣和紋理複製入口。不支援的分面填充、偏移及複製選項會回報命令錯誤。用模擬器的 QuartzCore 函式庫離線查找與實際啟動的驗證應分開報告。

`RN_M2V_SIMULATOR=1` 限定編譯時的 `RNMetalSimulatorUID`，核對 Apple 簽章、識別碼及完整路徑。預設僅允許 `SimMetalHost` 與 `SimRenderServer` 這兩個工作程序。只有在 `/Users/Shared/rednavi-simulator-metal-on` 為該使用者擁有的 0600 空白一般檔案、連結數為 1 時，才另外允許同一使用者的 `com.apple.CoreSimulator.CoreSimulatorService` 查詢 GPU。這項查詢的結果可能由服務快取，測試開關須在服務啟動前就位。切換時應先確認全部模擬器已關閉，且沒有 Xcode 工作正在進行。停用時移除測試建立的檔案並讓閒置服務重新啟動。原有裝置閘門、全域停用、`rednavi-simulator-off` 及拒絕清單仍有效。工作程序不取得桌面顯示目標。

只有經過身分核對的 SimMetalHost 會向反序列化器回報 4 位元組 IOSurface 列對齊。既有的 CGImage 列距可能是 68 或 584，與系統建議的新分配對齊不同。逐像素離屏測試另含 15 像素寬、列距 68 的填充樣本。其他工作程序、原生桌面及線性 MTLBuffer 都保留原設定。兩份 0.0.65 建置中，請使用來源雜湊 `ebfd43991df2802cbc83d415c13608b66fbaefef162e08ad768bf35eab3506c7` 的列距修正版。先前的建置會在 SpringBoard 轉換圖示紋理時引起 IOSurface validation failed。

用 RedNavi 的 `tools/sim_bench/run.py --require-booted` 配合外部崩潰監測，只針對專用測試機。記錄實際載入映像、模擬器日誌、命令完成率與畫面。UIKit 回呼或主機端離屏回放都不足以確認 App 內的 Metal 顯示。

命令編碼器在首次錯誤和提交時關閉編碼，避免每次呼叫都存取 atomic NSError。命令會保留近期重複資源的第一份引用直至完成，不省略綁定操作。大型 x420 的重試限於重新匯入時已沒有其他使用者的快取項目。回收空間時略過未完成、只存於裝置或曾有輸出寫入的副本。

`tools/check.sh` 的 `encoder_cost` 測量 Objective-C 編碼器至兩個替代 ABI 函式的成本，每組一次 setVertexBytes 及 256 次 draw。可用 `cargo test --release --offline --locked --lib bench_command_leases -- --ignored --nocapture` 對照不同資源重用率的引用管理成本。這兩項 CPU 測試均不提交 GPU 工作。端到端效果要以相同模擬器、畫面尺寸與工作負載的幀時間比較。

在簽署完成的建置目錄，以下兩項測試限於備妥復原措施的獨立離屏程序。它們不更換系統驅動，也不要求直接輸出。

```bash
./rn_m2v_ws_compositor "$PWD/RedNaviM2VDriver.bundle" --x420-recovery
./rn_m2v_ws_compositor "$PWD/RedNaviM2VDriver.bundle" --encode
```

第一項用八個其他大型紋理佔用預算，確認目標能回退且像素正確。釋放壓力後，重新匯入同一個目標並執行完整的雙平面測試。RX 7600 上的 0.0.62 重新匯入後仍為零個副本，0.0.63 恢復兩個。持續被用戶端持有的映射仍需放手才能升級。

第二項在 32 × 32 目標上以同一三角形重複繪製 256 次，交替改變顏色並在每幀完成後驗證像素。每個程序暖身 16 幀、取樣 128 幀。encode_ns 從一次 setVertexBytes 至最後一個 draw 返回，through_wait_ns 從相同起點量至 waitUntilCompleted 返回。兩者都不包含像素讀回。請以相同程式交錯測量新舊離屏 bundle。模擬器的 IPC、合成和顯示要另行測量。

## 0.0.54 原生 WindowServer 輸出

與 [RedNavi 的 P4 0.0.128 和 Accel2 0.0.22](https://github.com/darrenintr/RedNavi_navi33/blob/main/docs/architecture/navi33-p0.md) 配套使用。在 RedNavi 根目錄執行 `make test RN_M2V_DIR="$(cd ../rn-air2spirv/rn-m2v && pwd)"` 可檢查這個 checkout。先依下方步驟準備固定版本的上游。

選配桌面版使用標準 Metal 編碼器，只有經核心確認的合成器平面可以申請直接目標。GPU 完成繪製並同步整張 IOSurface 後才發布，保留其他讀者及回退共用的主機副本。實際使用 FX、插幀或遇到不相容編碼時保留一般輸出。獨佔且沒有讀者的私有介面另有契約。

`tests/native_output.m` 在 RX 7600 上驗證了 10 幀的 IOSurface 和後續 GPU 讀取，顯示端使用測試替身。實機第一次重啟仍載入 Accel2 0.0.21，未觀察到原生目標鎖存。只有 `navi33-render-targets.native_latched` 的增量可證明實體直接輸出。

## 大型 x420 桌布的合成快取

本版的 `plugin/x420.h` 和 `src/abi/x420.rs` 保留單一 IOSurface 匯入，亮度和色彩各自使用獨立的緩衝區和版本記錄。首次匯入須由已啟用合成器預算的裝置以 ShaderRead 讀取完整平面。僅處理 32 至 64 MiB、兩個平面互不重疊的 x420。亮度為 R16，色彩為半寬半高的 RG16。兩者都支援 Unorm 及 Uint。一般應用程式、其他多平面格式、未通過幾何檢查或無法同時配置兩個副本時沿用共享記憶體。

每次提交依 IOSurface seed 決定是否更新。相同的非零版本能重用。零值或變更要重新傳輸。個別平面若被 blit 寫入，回寫範圍止於該平面最後一列的有效像素，不能覆蓋另一個平面。兩個平面都不具備局部回寫或直接顯示資格。原來的單平面政策和 512 MiB 合成器預算不變。

- `make test-m2v-p0` 會驗證配置範圍、重疊和溢位拒絕、版本重用及失敗重試，並用合成的雙平面 IOSurface 驗證含邊界填補的偏移。
- `rn_m2v_ws_compositor /絕對路徑/RedNaviM2VDriver.bundle --x420` 僅供備妥復原措施的離屏 GPU 測試。它檢查兩個副本、首尾像素、穩定版本無重傳、編碼後 CPU 修改及單獨亮度回寫。主機測試只編譯這個程式。
- `x420_reuse_refresh` 依序記錄每段期間重用和要求更新的平面次數。比對同一桌布、解析度及動畫的 `shared_copy`、`managed_in`、`queued` 和每秒確認切換畫面的次數。兩個計數都為零時，沒有觀察到合格的平面使用。

2026-12-27 在 RX 7600、1920×1080、100 Hz 下，兩版都以原始 Mac Blue 執行同一個小型 Core Animation 動畫，關閉所有臨時桌布。登入後使用 WindowServer 日誌的 senderImageUUID 辨認實際版本。本機正常登出後仍執行 0.0.50，重新開機才載入 0.0.52。

| WindowServer 載入版本 | 每秒確認顯示的新畫面 | 平均 shared_copy | 平均排隊時間 | 排隊至少 8.192 ms 的命令 |
|---|---:|---:|---:|---:|
| 0.0.50 | 34.84 | 3697.5 MiB/s | 3.50 ms | 780 / 3230 |
| 0.0.52 | 71.34 | 15.5 MiB/s | 0.29 ms | 0 / 7689 |

更新率取自排除首秒後約 33 秒的全系統計數。其他欄位取自各兩段完整的 12 秒 WindowServer 紀錄。0.0.52 共重用 2636 次 x420 平面，要求更新 0 次，未觀察到佇列停滯或重設。這段測試仍有 510 次顯示請求被後續請求取代。未量測遊戲幀率。

較早的 0.0.50 對照每段約 26 秒，排除首秒後，原桌布、純色遮蓋、還原桌布每秒確認切換畫面的次數依序為 36.22、72.27、35.29。

之後在同一個 WindowServer 上，用系統內建 Mac Blue 靜態圖搭配不透明底層覆蓋原桌布，重跑同一個小型動畫。排除首秒後的 33.12 秒共確認切換 2,832 次，平均每秒 85.51 次。兩段完整的 12 秒紀錄中，WindowServer 的 `shared_copy` 為 28 及 23 MiB/s，原桌布的三段紀錄為 3,614、3,693 及 3,697 MiB/s。這些數字只反映當時的桌面合成負載。驗收驅動時應先關閉靜態覆蓋，再觀察原桌布的兩個平面能否重用。

## 與主倉庫整合

在相鄰的 RedNavi 倉庫執行 `make test-m2v`、`make mtl-m2v` 或 `make mtl-m2v-signed`。預設 `make mtl` 會偵測本目錄，可用 `RN_M2V_DIR` 指定其他路徑。主倉庫使用 `--output` 指定空目錄，並以 `--vcn-root` 帶入解碼器。通過檢查的 `build/Release/m2v/unsigned` 和 `build/Release/m2v/signed` 各自指向同一輪產出的桌面版、離屏版、SHA256SUMS 和介面清單。主倉庫的 `make mtl-legacy` 仍會寫入原有的 AIR 路徑。

- `src/abi/advanced.rs` 和 `pipeline.rs` 接收 object、mesh、tessellation、管線設定及多重採樣位置。直接和間接呼叫使用相同裝置的 runtime。
- `arguments.rs` 和 `reflection.rs` 從函式、特化常數、參數描述和管線取得型別、索引、巢狀佈局和綁定。沒有反射資料的 metallib 可以回傳 nil。屬性和函式常數按需要讀取。
- `functions.rs` 處理可見函式表、函式控制代碼和新增二進位函式。`indirect.rs` 連接間接指令的錄製、執行、重設、最佳化和複製。支援的種類仍受裝置功能約束。
- `resources.rs` 以 runtime 記憶體區塊建立 Shared／Private heap。自動配置會追蹤在用範圍。駐留集合在 commit 之後保留資源並向 encoder 宣告使用，實體記憶體管理由 RADV 負責。
- `tests/metal_coverage.m` 將必需和可選的協定方法、實作類別與呼叫規約核對結果寫入 `metal-coverage.json`。macOS 26.7.4 上的 30 個協定共 760 組，合併重複名稱後有 557 個 selector。這包含系統父類別的方法和明確回報不支援的入口。每個方法能否執行應另看功能測試。
- `tests/runtime_entries.py` 逐一呼叫預設版全部 227 個匯出函式，檢查空控制代碼、錯誤緩衝區、輸出指標和回收回呼。兩份 `*-entries.json` 另列出各自真正引用的函式。`tests/encoder_boundaries.m` 針對 5 個命令協定的 253 組方法驗證錯誤處理與空操作，記錄到 `encoder-boundaries.json`。這些測試不提交 GPU 命令。
- `--fx-header plugin/fx314.h` 使用獨立的 FX 標頭。這項檢查涵蓋 `fx314` 選配版額外的 `rn_m2v_fx_device`，不能用它推斷預設版已啟用 MetalFX。預設版不載入顯示輸出傳輸庫。`make mtl-m2v-p0` 的產物在主倉庫 `build/Release/m2v-p0/unsigned`。
- `RN_M2V_COVERAGE=1 make test-m2v` 使用 LLVM 量測主機測試中實際跑過的離屏版 Objective-C 函式。輸出的 `host-coverage/index.html` 可逐個檔案檢查未命中的行和分支。Rust 內部、桌面專用程式碼與實機操作不在此統計內。
- `device_boundaries.inc` 使用 runtime 的配置統計回報 `currentAllocatedSize`，包含記憶體池保留的空閒區段。裝置端可在 CPU 做像素與圖塊的區域換算。沒有對應後端的物件建立請求會直接拒絕，避免傳回系統父類別的異種資源。
- `tests/advanced.m`、`tests/reflection.m` 及 Rust 單元測試會檢查緩衝區寫入、錯誤處理、駐留快照、巢狀資源及跨語言資料結構。離線轉譯測試還覆蓋 mesh、曲面細分、間接命令和可見函式表。需要獨立 GPU 驗收時，離屏程式的 `--extended` 選項會額外核對共用 heap、駐留集合、反射及間接 compute 回讀。建置時只編譯此程序。

## 程式邊界

- `Cargo.toml` 直接依賴同一個完整 Git commit 下的 `metal2vulkan` 和 `metal2vulkan-runtime`；`metal2vulkan-air` 由上游解析。`Cargo.lock` 也要保留。上游是完整的獨立 checkout，不在 RedNavi BSD 樹中複製或修改 LGPL 程式碼。不要手改 `.upstream/`。
- `plugin/plugin.m` 做 Metal 物件、參數與錯誤的橋接。`plugin/plugin_ws.m` 的兩種建置共用具型別的方法，不對缺少的 selector 自動回傳零。`plugin/rn_m2v.h` 是與外部 dylib 的 C 介面。`@loader_path` 限定同包 runtime。
- `src/abi/{pipeline,resources,encoding,commands,events}.rs` 只依賴上游公開 API。AIR 解析、特化、轉譯、資源、編碼和執行交給上游；沒有舊的 AIR v4／手寫 Vulkan 平行路徑。`src/slots.rs` 負責上游要求由消費者分配的資源編號。具名及內建 sampler 共用同一分配池，命令完成前不釋放編號。匯入的 IOSurface / no-copy 記憶體由 runtime 的 release 回呼歸還。
- IOSurface 是資源，不代表要顯示。通用探測版不連結 DCN 傳輸庫。錯誤保留在 command buffer，失敗時不再提交殘缺畫面。預設離屏版只在列名測試程式中註冊 `RedNaviMTLDevice`。

## 重建與離線驗證

需要 macOS Command Line Tools、Cargo/Rust（符合上游 MSRV）、本機 Cargo 相依快取、含指定 commit 的本機 `../metal2vulkan`，以及此版 macOS 的 CoreDisplay、QuartzCore metallib。已準備好快照時不需要原始倉庫。工具只使用本機 Git，沒有自動追蹤 master。

```bash
python3 -I tools/upstream.py prepare
```

`prepare` 也接受 `--source /path/to/metal2vulkan`。它只從本機 Git 物件取出指定 commit，不會把未提交的變更帶進來。要檢查實際解析的三個 crate 及快照是否乾淨：

```bash
python3 -I tools/upstream.py check
```

```bash
SPIRV_VAL="$HOME/rednavi/inputs/vk/spirv-val" bash tools/check.sh
```

`SPIRV_VAL` 指向可信的 SPIRV-Tools；省略時只檢查模組頭及編譯結果，不做外部驗證。檢查使用上游 `amd-780m-radv` **離線資料**，不是 RX 7600 的實測。測試包含 compute、RGBA/BGRA、CoreDisplay 的 ColorFill / GPUPass、QuartzCore 合成管線、ABI 生命週期、拒絕載入和失敗回呼。輸出為不含 Vulkan loader 或 ICD 的測試 bundle。既有的 `src/bin` 及硬體測試只編譯，不執行；其中部分會開已安裝的 ICD，不能視為 CPU 測試。

## 顯示交接與候選版

```bash
bash tools/build-display.sh --sign
```

可用 `RN_M2V_VK_DIR` 指定已簽署 RADV 所在目錄，用 `RN_M2V_LOADER` 指定雜湊匹配的 Vulkan loader。這個命令使用本機 RedNavi 的三層憑證及 `rcodesign 0.29.0`，只簽新建的候選副本，預設放在 `target/display.*/`。先簽 vk 與 MacOS 下的 dylib，再排除已簽過的 dylib 並封裝外層。封裝後逐一核對憑證鏈和 runtime 雜湊。未指定 `--sign` 時不讀簽名金鑰。兩個版本都使用已核對雜湊的 Khronos loader 和同包 RADV；透過上游 `Instance::with_drivers` 的 exclusive direct loading 選擇 ICD，避免使用排除 WindowServer 的系統 passthrough shim，不改全域環境。實機請使用同目錄的 `rn_m2v_floor`，而非舊版 `src/bin` 的硬編碼路徑。

- `RedNaviM2VDriver.bundle` 給獨立的 `rn_m2v_plugin_test`、`rn_m2v_ws_probe`、`rn_m2v_ws_compositor`。每個程式都以側載 bundle 的絕對路徑為參數。`metadata/rn_m2v_ws_probe` 及 `coverage/rn_m2v_ws_probe` 僅檢查方法與類別，不開裝置。
- `RedNaviMTLDriver.bundle` 是 `RN_M2V_DESKTOP` 候選版，要求 RedNaviAccel2 服務和 `RedNaviMetalGate=2`。桌面版接受系統 WindowServer 映像，選用解碼版另接受 Chrome 的 GPU 輔助程序。
- `plugin/game_client.h` 讓非 root 執行的 `/Applications/Roblox.app/Contents/MacOS/RobloxPlayer` 在 HUD 和 MetalFX 都關閉時使用 Metal。主程式須通過 Apple 簽章、識別碼 `com.roblox.RobloxPlayer` 和團隊 `2CFABCH843` 檢查。選單列及安裝程式不符合這條規則。類別註冊和建立裝置時都檢查停用和拒絕檔案。可將 App 路徑傳給 `tests/game_client.m` 編譯出的測試程式核對簽章，不會啟動遊戲。
- `plugin/commands.m` 保留 enqueue 次序，在每個 queue 的工作序列中依序提交及等待上游，使用另一條序列執行使用者回呼。`commitAndWaitUntilSubmitted` 等待 IOSurface 發布；`waitUntilCompleted` 在回呼外也等待完成回呼。`plugin/display.m` 對 render store 和 blit 的 IOSurface 目的地去重，完成後以寫入解鎖更新 seed；不把讀取當作寫入。drawable 的三種 present 請求延到成功完成後執行。失敗不呼叫 drawable；多表面發布不是原子交易。
- 預設桌面版依賴 `RedNaviAccel2` 現有的 IOSurface 主機拷貝分支來選擇顯示平面和可見區域，不自行映射顯存、申請 DCN 租約或 flip；不得和另一個直接輸出的 owner 混用。`tests/display.m` 在真實 IOSurface 上模擬 GPU fence 及 drawable，並不驗證實際 GPU、實際像素或螢幕。

### 0.0.49 桌面合成記憶體與壓力測試

WindowServer 和離屏合成測試可按需保留最多 512 MiB 的 IOSurface 裝置端副本。Chrome 等其他用戶端仍採 256 MiB 上限。這是副本的預算，未包含 Vulkan 配置池、紋理影像及其他顯存。單張大小、平面格式、更新種子和發布完成的檢查沿用先前邏輯。超出預算或無法分配本機顯存時，沿用共享記憶體路徑。

在建置產物的目錄內，用各自獨立的程序執行以下測試。

```bash
./rn_m2v_ws_compositor "$PWD/RedNaviM2VDriver.bundle" --pressure
./rn_m2v_ws_compositor "$PWD/RedNaviM2VDriver.bundle" --overflow
```

兩個測試分別保留 32 與 66 張 1080p 紋理，再合成 12 張其他來源，逐幀檢查輸出顏色和發布種子。後者刻意耗盡新版預算，驗證回退。離屏耗時包含其他程序佔用 GPU 造成的等待，不能直接換算為桌面換幀率。

WindowServer 每約 12 秒記錄一次彙總。`mirror_MiB_now_peak` 是當前與歷史最高保留量。`budget_misses` 和 `total_misses` 分別是本期與累計因預算不足放棄建立副本的次數。已存在的共享副本仍可繼續使用，判讀時也要看 `shared_copy`、`imported` 和 `host_memory` 的資料量，這些統計會重疊。`queued` 包括 GPU 計時開始前的上傳和等待。

### 0.0.48 選用 VideoToolbox 解碼與桌面統計

從本目錄執行，將最後的路徑換成 RedNavi 原始碼目錄。

```bash
bash tools/build-display.sh --sign --vcn-root ../RedNavi_navi33
```

只有桌面版包含 `librn_vcn.dylib` 和 FFmpeg 相依庫。建置時先簽署全部 `Resources/vk/*.dylib`，再簽署 `MacOS/*.dylib` 和 bundle。Chrome 的 GPU 輔助程序通過角色、服務與控制檔檢查後，從同一個 bundle 載入解碼器並非同步註冊。WindowServer 不開啟視訊佇列。建立 `/Users/Shared/rednavi-chrome-off` 可停用新啟動的 Chrome 輔助程序的這條路徑。修改現有 `rednavi-deny` 或 `rednavi-on` 清單後，需重新建置以核對適用於 Chrome 的決定。更新 bundle 後需完整退出再開啟 Chrome。

在建置輸出的 `target/display.*/` 內，分別用新程序執行下列實機測試。RADV 會保留同一程序已協商的最低介面版本，個別測試無法發現解碼器先協商到 v5 導致 Metal 初始化失敗的問題。

```bash
./video_and_metal "$PWD/RedNaviMTLDriver.bundle" video-first
./video_and_metal "$PWD/RedNaviMTLDriver.bundle" metal-first
```

另外執行 RedNavi 的 `rn_vt_decoder_test`，檢查 H.264 和 HEVC 交錯排序、暫停續播與未主動要求排空時的最後一幀。驗證瀏覽器時，同時核對輔助程序的硬解工作階段、實際播放幀數及 `RedNaviAccel2` 的 `VCN Submits` 增量。這是全卡計數，其他應用程式也可能產生提交。

桌面合成會省去經著色器反射確認唯讀的來源紋理回寫。新啟動的 WindowServer 載入後，可用以下指令檢查合成耗時與傳輸量。

```bash
/usr/bin/log show --last 1m --style compact --predicate 'subsystem == "org.rednavi.m2v" AND category == "pacing"'
```

### 0.0.43 畫面交接與重複上傳測試

有 IOSurface 寫入、且未編碼事件等待的命令，呼叫 `waitUntilScheduled` 或 `commitAndWaitUntilScheduled` 時會等 GPU 回寫與 IOSurface 發布完成，避免主機端先讀到上一幀。一般命令仍可並行提交。顯式事件等待可能由呼叫者發出信號，此時若 CPU 要取用結果，請等命令完成。排程回呼仍代表已排程。

`src/abi/surfaces.rs` 透過上游 managed buffer 在獨顯保留 IOSurface 副本，一般應用程式的預算為 256 MiB，合成器為 512 MiB。提交時依 seed 更新，寫入後在同一命令尾端同步回主機。單平面快取適用於每像素 4 位元組、高度超過 96 像素、配置長度介於 256 KiB 與 32 MiB 的表面。合成器另可快取上文所述的大型 x420。seed 為零時一律重傳。外部寫入者須依規定更新 seed。若無法配置本機顯存則沿用共享記憶體。

進入本次建置印出的 `target/display.XXXXXXXX` 目錄後，在有復原環境的測試機執行以下離屏檢查。

```bash
shasum -a 256 -c SHA256SUMS
./rn_m2v_ws_compositor "$PWD/RedNaviM2VDriver.bundle"
./rn_m2v_ws_compositor "$PWD/RedNaviM2VDriver.bundle" --handoff
./rn_m2v_ws_compositor "$PWD/RedNaviM2VDriver.bundle" --pacing
```

`--handoff` 輪替兩種排程等待並檢查 80 幀 1080p 的發布順序和每個像素。`--pacing` 驗證重用、CPU 改動、局部寫入、六個來源的內容與耗時。離屏量測無法推算桌面實際換幀率。由新啟動的 WindowServer 載入桌面版後，請以相同解析度、更新率及負載重跑 RedNavi 的 `rn_anim_pacing --mode ca --seconds 6 --size 960x540`，比較實際換幀和重複幀，另重測切換桌面與拖曳視窗。

## 更新與回退

先在獨立的上游倉庫取得並審查目標 commit。以下以該倉庫的 HEAD 為例。確保不在更新或建置期間編輯適配層。使用 `trial` 只驗證，不切換；也可以直接傳完整 40 位 SHA。

```bash
SPIRV_VAL="$HOME/rednavi/inputs/vk/spirv-val" python3 -I tools/upstream.py trial "$(git -C ../metal2vulkan rev-parse HEAD)"
```

確認輸出的目標 SHA 後，以 `apply` 取代 `trial`，並傳入剛驗過的**完整 SHA**。`apply` 會再跑一次候選驗證，而不是信任過期結果。快照、暫時專案、候選 lock 與建置目錄分開；一般失敗、缺少相依、API 不相容、工作區有額外檔案或測試失敗時停止，不改現用版本。只有通過後才替換 `Cargo.toml` 和 `Cargo.lock`，從不覆蓋本地橋接程式。管線快取按版本隔離。

若版本確有變動，工具會列出 `.upstream/previous-…` 備份路徑。回退使用 `python3 -I tools/upstream.py restore` 加備份目錄作為參數；會先驗證舊版本，其他 manifest 修改不會被靜默覆蓋。兩個檔案分別原子替換，並非跨檔案交易；中途斷電時請比對備份中的兩個檔案後成對復原。保留舊快照和備份直至硬體驗證完成。更新上游並不會更新已安裝的驅動。

## 尚未通過的上線條件

0.0.50 仍缺少 tile shader 執行、光線追蹤與相交函式表、稀疏資源映射、GPU 效能計數器、tensor、跨程序共享事件、非繼承光柵狀態與 mesh 間接命令。部分 GPU 資源 ID、二進位封存、動態函式庫和私有 SPI 也不完整。多平面與其他影像格式要逐一做像素驗收。裝置的 Metal 4 和 MetalFX 尚未接入，主倉庫的 FSR 測試使用另一個後端。面板的 `RN_VT_DECODER_REGISTER=0` 會停用 Chrome GPU helper 的這條路徑，`MTL_HUD_ENABLED` 由系統處理。外置版不讀 `RN_METAL_REQUEST` 或 `RN_MTL_EXPERIMENTAL_METAL4`。

實機驗證須另有獨立顯示或遠端復原通道及已驗證的回退版本。應先在獨立程序確認查詢、compute、離屏像素、IOSurface 主機與 GPU 回讀一致性、逐幀資源回收和長時間壓力測試。真正的顯示路徑還必須另外驗證Accel2 主機拷貝、完成同步、錯誤恢復及 WindowServer 的 SPI。不能以解除程序限制代替這些工作。
