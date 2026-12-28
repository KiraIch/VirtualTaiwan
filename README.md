# Virtual Taiwan (虛擬台灣) — 全台灣街景與地形模擬

100% Code-First、執行期零外部 API 的台灣模擬專案。範圍涵蓋 **台灣本島、澎湖、蘭嶼、綠島與小琉球**（1120×1536 張 256 m 圖磚，TWD97 TM2 座標，1:1 比例；不含金門與馬祖）。桌面版與網頁版（WebGPU）共用同一份程式與資料。

## 哪些是真實資料，哪些是程序化近似

| 內容 | 來源 |
| :--- | :--- |
| 地形、海拔、中央山脈 | 內政部 20 m DEM，烘焙成 64 m（全台）與 16 m（細節區）網格 |
| 海岸線、縣市界、地名、山峰 | OpenStreetMap |
| 國道、快速道路、省道、主要道路、高架與隧道 | OpenStreetMap（全台）；橋面與隧道高程由求解器依坡度限制推估 |
| 高鐵、台鐵、捷運軌道 | OpenStreetMap 線形；班距與車速為固定近似值 |
| 巷弄、建築輪廓、店家、站牌、YouBike 站、路樹 | OpenStreetMap，**只限細節區**（見 `tools/bake_tw/fetch_osm.py` 的 `DETAIL_AREAS`） |
| 公車路線與站序 | OpenStreetMap 公車路線關係（台北、台中、台南、高雄、花蓮、新竹、基隆、嘉義一帶，每 30 km 方格最多 12 條，共 219 條）；班距、停站時間與站間距為固定近似值，不是時刻表 |
| 細節區外的街區與巷弄 | 程序化填補，畫面右下角會標示「程序化街區」 |
| 樓高、外牆、招牌樣式、未命名店家的店名、車輛、行人、室內 | 程序化生成；地標為簡化幾何 |

`assets/map/index.json` 列出實際收錄的區塊。`assets/baked_tiles/` 的公館 mock 圖磚只供測試與管線驗證，遊戲不讀取。

## 快速啟動（macOS）

直接雙擊根目錄的 **`run_virtual_taiwan.command`**，或在終端執行：

```bash
./run_virtual_taiwan.command          # Release 最佳效能啟動桌面版
./run_virtual_taiwan.command --dev    # 開發模式啟動（編譯較快）
./run_virtual_taiwan.command --web    # 建置靜態網頁版 dist/（Cloudflare / GitHub Pages）
./run_virtual_taiwan.command --test   # 執行所有 Python + Rust 自動化驗收
```

## 架構總覽

| 路徑 | 職責 |
| :--- | :--- |
| `crates/tw_core/` | **純模擬核心（零渲染／視窗／音訊依賴）**：契約、地圖區塊解碼（`map_chunk`）、圖磚組合（`world_tile`）、地標、街道配置、地形 LOD、路網、大眾運輸與列車、行人、80% 室內 PCG、差異存檔、雙模式駕駛與 `tw_chaos` 交通 AI、200+ NPC Utility AI、程序化回退 |
| `crates/tw_render/` | **Bevy 0.20 + Rapier3D 0.37 客戶端**：浮動原點、圖磚合併網格與三級 LOD、四元樹遠景地形、程序化 PBR 貼圖、招牌圖集、日夜與天氣、物件池車流／行人／列車、旅行選單、街拍模式、`TierConfig` 分級、`--capture` 離屏量測 |
| `crates/tw_debug/` | **God Mode 除錯工具**：`F1` 面板、即時 FPS/ms、路網／號誌／NavMesh／碰撞框 Gizmos、`tw_chaos` 調參、HUD 抽象層（桌面 bevy_ui／網頁 DOM） |
| `contracts/` | 跨語言 JSON Schema (Draft 2020-12)：`tile_v1`、`transit_v1`、`manifest_v1`、`delta_save_v1`、`map_chunk_v1`、`map_docs_v1` |
| `tools/bake_tw/` | `fetch_osm.py`（Overpass 下載，可續傳）、`bake_taiwan.py`（全台烘焙）、`bake.py`（mock／單區圖磚）、`validate_baked.py`（Schema 與幾何驗證） |
| `assets/manifest.json` | 26 種台灣街景、載具、大眾運輸、室內家具與可抓取小物件註冊表（CC0 槽位＋程序化回退） |

## 操作按鍵一覽

| 按鍵 | 功能 |
| :--- | :--- |
| `N` | 全台旅行選單（地標與各縣市，方向鍵選擇、`Enter` 前往；`B` 把目前座標、視角、時間與天氣存成書籤，`Delete` 刪除書籤） |
| `I` | 全螢幕地圖：`WASD` 移動、滾輪或 `Q`/`E` 縮放、點擊或 `Enter` 設定目的地（路面顯示導引箭頭）、`G` 直接前往、`Backspace` 取消導航 |
| `O` | 畫質設定：預設組合、自動調整、解析度（網頁）、視距、陰影、抗鋸齒、環境光遮蔽（桌面）、泛光、車流人流、視野角度 |
| `W A S D` / 方向鍵 | 移動／油門煞車（`Shift` 加速） |
| `Q` / `E` / 右鍵拖曳 | 轉向與自由滑鼠視角（yaw / pitch） |
| `PageUp` / `PageDown` (`Z`) | 升降視點：樓層探索或空拍（最高 1500 m） |
| `V` | 切換第一人稱／第三人稱 |
| `J` | 小地圖：近／中／遠三段比例，再按一次關閉；開車且視窗較窄時自動移到儀表上方 |
| `P` | 街拍模式（凍結時間：`1–4` 焦段、`[`/`]` 光圈、`C` 濾鏡、`T` +2 小時、`Y` 天氣、`Space`/`F12` 拍照存檔、`5` 自由攝影機（`WASD`、`PageUp`/`PageDown`、`Q`/`E` 傾斜）、`6` 構圖線、`7` 暗角、`8` 顆粒、`9`/`0` 曝光補償、`;`/`'` 手動對焦、`\` 恢復自動對焦、`/` 長曝光車軌（關／4／8／15 秒，按快門後時間流動，結束時自動拍下）；桌面存到 `screenshots/`，網頁由瀏覽器下載 PNG） |
| 手把 | 左搖桿移動／轉向、右搖桿視角、`RT`/`LT` 油門煞車、`A` 互動或確認、`B` 上下車或返回、`X` 載具、`Y` 視角、`Start` 旅行、`Select` 地圖、十字鍵上 街拍／右 畫質／下 小地圖／左 駕駛模式；撞擊震動僅桌面 |
| `M` | 切換街機／擬真駕駛物理 |
| `[` / `]` | 駕駛時的左／右方向燈（轉彎時自動打燈、回正後取消；街拍模式中為光圈） |
| `Tab` | 切換步行／機車／計程車／自小客車／YouBike |
| `B` / `U` | 上下鄰近公車或列車（`B`）／租還 YouBike 2.0（`U`） |
| `F` / `G` / `R` | 抓放物品（`F`）／丟擲（`G`）／開關門燈（`R`） |
| `H` | 坐下休息（附近的椅子、沙發、床或公車亭，否則席地而坐）／起身；移動也會起身 |
| `X` / `,` / `.` | 靜音／音量減／音量加（網頁在第一次點擊或按鍵後才有聲音；Linux 原生建置需要 ALSA 開發套件） |
| `K` / `L` | 快速存／讀檔（桌面 `saves/quick_save.json`，網頁 localStorage） |
| `F1` / `` ` `` | 開關 God Mode（`F2–F5` Gizmos、`-`/`=` `tw_chaos`、`F6` 天氣、`F7` 時間流速、`F8` 強制切換效能分級、`Shift+F8` 切換 MSAA／FXAA 抗鋸齒、`Ctrl+F8` 開關環境光遮蔽（SSAO，僅桌面）、`F9–F11` 台北傳送：公館／台大／101信義、`Shift+F9–F11` 新北傳送：淡水／板橋／九份、`Alt+F9–F11` 北桃宜傳送：基隆港／桃園機場／羅東夜市） |

## 免費靜態網頁部署（GitHub Pages / Cloudflare Pages）

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.131 --locked   # 必須與 Cargo.lock 的 wasm-bindgen 相同
./tools/build_web.sh                                        # 產出 dist/，並檢查 25 MiB／20,000 檔限制
python3 -m http.server 8080 --directory dist                # 本機預覽 http://localhost:8080/
```

所有路徑都是相對路徑，可部署在 `https://<帳號>.github.io/<專案>/` 這類子路徑。wasm 以 gzip 檔提供，由 `index.html` 用 `DecompressionStream` 解壓；地圖以靜態 JSON 依位置載入。瀏覽器必須支援 WebGPU。網址加上 `#緯度,經度,方位角,小時`（例如 `#25.0305,121.5640,5,18`）可直接從該處開始。

- **GitHub Pages：** 把專案（包含 `assets/map/`）推送到 `main`，在 `Settings > Pages > Source` 選 `GitHub Actions`，由 [.github/workflows/deploy-pages.yml](.github/workflows/deploy-pages.yml) 建置並部署。
- **Cloudflare Pages：** 在本機執行 `build_web.sh`，於 Cloudflare 主控台建立 Pages 專案並直接上傳 `dist/`；快取標頭在 `dist/_headers`。

## 地圖資料來源與重新烘焙

- 路網、建築、店家與界線：© OpenStreetMap contributors，[ODbL 1.0](https://www.openstreetmap.org/copyright)。`assets/map/` 是衍生資料庫，散布時須沿用 ODbL 並保留標示。
- 地形：內政部「20 公尺網格數值地形模型資料」，[政府資料開放平臺資料集 35430](https://data.gov.tw/dataset/35430)，政府資料開放授權條款第 1 版。

```bash
pip install numpy scipy pillow opencv-python-headless
python3 tools/bake_tw/fetch_osm.py --out <新的下載目錄>      # 可中斷續傳，遵守 Overpass 使用限制
python3 tools/bake_tw/bake_taiwan.py --osm <下載目錄> --dem <DEM 解壓目錄> --out assets/map
# 只重建 transit.json（公車、捷運站、YouBike）
python3 tools/bake_tw/bake_taiwan.py --osm <下載目錄> --out assets/map --transit-only
python3 tools/bake_tw/validate_baked.py
```

## 離屏量測

```bash
cargo run --release -p tw_render -- --capture <輸出目錄>     # VT_TIER=web 或 mobile 可切換分級
```

依固定視點輸出截圖，並印出實體數、網格數、三角形數與幀時間。超過 60 ms 的幀會另外列出各階段的「經過時間／處理器時間」，兩者差距大表示在等待或被系統暫停，不是程式本身在計算。

網頁版的比較方式：把舊的 `dist/` 複製到別處，兩個版本一起開，輪流載入數次，在主控台執行 `await vtb.bench()` 後比較各輪的中位數。輸出包含每幀處理器時間（ms）、draw call、三角形數，以及啟動與亮屏時間。幀由固定 60 Hz 的訊息迴圈驅動，分頁被遮住也能量；它不代表實際 fps，也不含 GPU 時間。

```bash
python3 tools/web_bench/serve.py now=dist before=<舊的 dist>
```

要看各函式的耗時，用 `wasm-bindgen --target web --out-dir <目錄> target/wasm32-unknown-unknown/wasm-release/tw_render.wasm` 產生保留函式名稱的版本，再執行 `vtb.sum(await vtb.prof(20000))`（需要 Chromium 系瀏覽器）。

## 使用外部 CC0 資產與真實圖資

- **外部 3D 模型／VRM：** 將對應 `.glb` 放入 `assets/cc0_packs/<id>.glb`（`<id>` 見 `assets/manifest.json`；角色檔名為 `player_avatar.vrm` 或 `player_avatar.glb`），重新啟動後生效；網頁版需重跑 `build_web.sh`，它會複製檔案並產生 `assets/cc0_packs/index.json` 清單。檔案缺少、損壞或超過 12,000 個三角形時沿用程序化模型並在記錄中說明。
  - 模型啟動時烘成頂點色網格，等比例縮放到 manifest 的 `aabb_m`，正面為 glTF 的 +Z，與程序化模型共用材質、合批與實體池。貼圖只在頂點取樣，因此適合低多邊形、色塊或調色盤貼圖的模型；細緻貼圖、金屬光澤、骨架與動畫不會保留（玩家外觀因此是靜態姿勢）。
  - 會替換的項目：室內家具與可抓取物件、路燈、公車亭、捷運出口、變電箱、垃圾桶、行道樹、停放的機車、公車、計程車。不替換：紅綠燈（燈面由號誌程式控制）、YouBike 停車柱、騎乘中的機車與單車（騎士是模型的一部分）、門、冷氣、招牌、騎樓柱。
- **真實 OSM 圖資烘焙：**
  ```bash
  python3 tools/bake_tw/bake.py --source real --input-dir <raw_dir> --out assets/baked_tiles
  python3 tools/bake_tw/validate_baked.py
  ```

## 自動化驗收指令

```bash
python3 tools/bake_tw/test_bake_real.py
python3 tools/bake_tw/test_validate_map.py
python3 tools/bake_tw/validate_baked.py
cargo tree -p tw_core --offline
cargo test --release -p tw_core --offline
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo check --target wasm32-unknown-unknown -p tw_render --offline
```
