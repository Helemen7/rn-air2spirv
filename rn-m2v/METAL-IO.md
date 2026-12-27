# 外置 rn-m2v 的 Metal I/O

## 可重跑的呼叫清單

在 `rn-m2v/` 執行。預設只讀本地原始碼，無需連網或開啟裝置。

```sh
python3 -I tests/io_inventory.py
python3 -I tools/io-inventory.py > /tmp/rn-calls.tsv
# 可選，在 Mac 加入同一版的主機報告和公開協定表
python3 -I tools/io-inventory.py --reference /path/to/Reference > /tmp/rn-mac-calls.tsv
```

工具依 `tests/metal_coverage.m` 的類別映射，掃描 `plugin/plugin.m`、其引入的 .inc、`plugin/commands.m`，再對照 `tests/registration.m` 的公開及 SPI 選取項目和 `tests/io_evidence.tsv` 的人工核對測例。每一列是一項線索，可能包含輔助方法。源碼掃描會漏掉自動產生的方法和部分巨集，不能據此宣稱缺少 selector。可加 `--protocols FILE.tsv`，欄名使用 `protocol`、`selector`，其他欄位可保留。原始編碼與 JSON 不進 Git。

- `source-only` 表示找到方法。未比對原生呼叫規約時 `abi` 為 `unverified`。只有註冊測例或呼叫規約證據的列標 `abi-only`。有 `metal-coverage.json` 才能辨別實際 owner、`inherited` 和 `abi-mismatch`。沒有足夠線索的列為 `unresolved`。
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
