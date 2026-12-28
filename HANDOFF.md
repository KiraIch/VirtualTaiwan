# Virtual Taiwan (虛擬台灣) — 跨階段交接紀錄 (`HANDOFF.md`)

## Phase 0：骨架、契約與憲法 — ✅ 已完成

**完成日期：** 2026-12-27  
**技術棧鎖定：** `rustc 1.100.1` / `cargo 1.100.1` / `bevy 0.20.1` / `bevy_rapier3d 0.37.0` (`rapier3d 0.36.1`) / `serde 1.0` / `serde_json 1.0` / `thiserror 2.0`

### 1. 已建立檔案清單

- **根目錄：** `.gitignore`、`AGENTS.md`、`Cargo.toml`、`Cargo.lock`、`HANDOFF.md`
- **跨語言契約 (`contracts/`，JSON Schema Draft 2020-12)：**
  - `contracts/tile_v1.schema.json`
  - `contracts/transit_v1.schema.json`
  - `contracts/manifest_v1.schema.json`
  - `contracts/delta_save_v1.schema.json`
- **資產目錄 (`assets/`)：**
  - `assets/manifest.json`（定義 **26 種**台灣核心街景、載具、大眾運輸、室內家具與可抓取小物件，全部具備 AABB、碰撞體型態、物理分級、CC0 來源資訊與程序化回退規格）
  - `assets/baked_tiles/.gitkeep`
  - `assets/cc0_packs/.gitkeep`
- **離線烘焙工具骨架 (`tools/bake_tw/`)：**
  - `tools/bake_tw/pyproject.toml`
  - `tools/bake_tw/bake.py`（支援 `--source mock|real`、`--out`、`--input-dir`）
  - `tools/bake_tw/validate_baked.py`
- **Rust Workspace (`crates/`)：**
  - `crates/tw_core/`（零渲染/視窗/音訊依賴）：
    - `contracts.rs`（對應 4 份 Schema 的 Serde 結構、嚴格 `.validate()` 檢查、`compute_building_seed()` FNV-1a 確定性種子）
    - `procedural_fallback.rs`（`resolve_asset()` / `generate_fallback_model()`：外部 glTF 缺失時自動依 manifest 生成程序化幾何基元）
    - 預留模組：`road_graph.rs`、`transit_sim.rs`、`pcg_interior.rs`、`delta_save.rs`、`traffic_ai.rs`、`npc_utility.rs`
  - `crates/tw_debug/`：`TwDebugPlugin`、`DebugOverlayState`（含 `tw_chaos` 與 `weather_override: Option<WeatherState>`）
  - `crates/tw_render/`：`main.rs`（載入 `assets/manifest.json` 並啟動 Bevy + Rapier3D + TwDebugPlugin）、`physics_bridge.rs`、預留模組（`tier_config.rs`、`world_stream.rs`、`vehicle_ctrl.rs`、`camera_photo.rs`、`avatar_vrm.rs`）

### 2. 已驗證的驗收指令與結果

| 指令 | 結果 |
| :--- | :--- |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染/視窗/音訊 crate） |
| `cargo check --workspace --offline` | ✅ Exit 0（`tw_core`、`tw_debug`、`tw_render` 全數通過） |
| `cargo test -p tw_core --offline` | ✅ **9 passed, 0 failed**（含 4 份契約往返測試、負面驗證、真實 `assets/manifest.json` 載入與 26 項資產程序化回退驗證、確定性種子測試） |
| `cargo test --workspace --offline` | ✅ Exit 0（9 passed, 0 failed） |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤；已於 `tw_debug` 接上 `tw_core::contracts::WeatherState` 消除 unused dependency 警告） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（4 份 Schema 與 manifest 皆為合法 JSON） |
| `python3 tools/bake_tw/bake.py --source mock` | ✅ Exit 0 |

### 3. 環境備註

- 系統預設 `python3` 為 3.9.6，另安裝有 `/opt/homebrew/bin/python3`（Python 3.15）與 `/opt/homebrew/bin/uv`。進入 Phase 1A 實作 `tools/bake_tw` 時應使用 `uv` 或 Python 3.10+ 環境以符合 `pyproject.toml`。
- 已於 `tw_debug` 與 `tw_render` 完成 Bevy 0.20 + `bevy_rapier3d 0.37` 的首次編譯快取，後續增量編譯僅需數秒。

### 4. 下一階段：Phase 1A 交接待辦

1. 實作 `tools/bake_tw/bake.py`：`--source mock`（合成台北公館～台大 1.5km × 1.5km 區域，包含羅斯福路、新生南路、公車專用道、捷運公館站、50+ 棟建築）與 `--source real`（OSM/NLSC DEM/TDX）。
2. 擴充 `tools/bake_tw/validate_baked.py`：完整 JSON Schema 驗證、建築多邊形自交檢查、DEM 無 NaN/Inf 檢查。
3. 實作 `crates/tw_core/src/road_graph.rs` 與 Headless 驗收測試（路網連通率 > 98%、無自交建築多邊形、DEM 高度有效）。
4. 實作 `crates/tw_render/src/world_stream.rs`：載入 3×3 圖磚、地形網格、建築外殼、遠景山脈 LOD 與邊界柔和折返提示。

---

## Phase 1A：離線圖資烘焙與公館 1.5km 可走動街區 — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **離線圖資烘焙管線 ([tools/bake_tw/bake.py](tools/bake_tw/bake.py))：**
  - `--source mock`：確定性合成公館～台大 **6×6（1536m × 1536m）** 圖磚，包含連續台北盆地 DEM（17×17/磚）、羅斯福路四段、新生南路三段、基隆路三段、辛亥路二段、台大椰林大道等具名路網與公車專用道、**144 棟**建築（矩形與 L 型多邊形、騎樓退縮、用途分類、≥ 80% 可進入、捷運公館站、台大館舍、便利商店與小吃店）、**305 件**對應 `assets/manifest.json` 的街景物件，以及 `transit.json`（公車 236/251/606/74、捷運松山新店線 G07/G08、5 座 YouBike 2.0 站點）。
  - `--source real`：支援 Overpass QL 抓取與 `--input-dir` 本機 `osm.json` 解析，無網路或缺少檔案時明確報錯，絕不靜默退回假資料。
  - 修正 Python `compute_building_seed()` 四捨五入模式為 `_round_half_away`（round half away from zero），與 Rust `f64::round()` 位元級完全一致。
- **完整驗證腳本 ([tools/bake_tw/validate_baked.py](tools/bake_tw/validate_baked.py))：**
  - 優先使用 `jsonschema`，未安裝時使用內建 Draft 2020-12 嚴格驗證器（純標準庫，相容 Python 3.9+）。
  - 檢查所有 36 張圖磚、`transit.json`、`manifest.json`、DEM 有限數值與邊界、建築多邊形零自交、物件 `asset_id` 參照完整性。
- **純核心路網與幾何驗證 ([crates/tw_core/src/road_graph.rs](crates/tw_core/src/road_graph.rs))：**
  - `RoadGraph::from_tiles()`（跨圖磚 0.5m 節點縫合、雙向有向邊、公車專用道、機車待轉區）。
  - `RoadGraph::connectivity_ratio()`（迭代式 Tarjan SCC 演算法）。
  - `RoadGraph::signal_phase_at()` 四相位紅綠燈狀態機。
  - `polygon_is_simple()`、`polygon_signed_area()`、`terrain_is_valid()` 與完整 Phase 1A Headless 驗收測試。
- **Bevy 3×3 圖磚串流 ([crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs))：**
  - 載入 `assets/baked_tiles/tile_*.json`，於玩家周圍動態維護 3×3（最多 9 張）圖磚。
  - 地形網格、柏油/公車專用道（暗紅磚色）道路帶、支援凹多邊形 ear-clipping 屋頂的建築外殼、透過 `tw_core::procedural_fallback::resolve_asset()` 自動生成街景物件幾何體。
  - 遠景台北盆地環狀山脈 LOD（36 段，陽明山/新店方向隆起）。
  - 邊界柔和折返提示 HUD（進入邊界 40m 內顯示警示並柔和推回）。
  - 第一人稱漫遊移動（`WASD`/方向鍵移動、`Q`/`E`/左右鍵轉向、`Shift` 加速）。

### 2. 已驗證的驗收指令與結果

| 指令 | 結果 |
| :--- | :--- |
| `python3 tools/bake_tw/bake.py --source mock` | ✅ 產出 36 張圖磚（144 棟建築、305 街景物件）與 `transit.json` |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（`stdlib-draft2020-12`：36 tiles、144 buildings 零自交、305 props、`transit.json`、`manifest.json` 全數通過） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染/視窗/音訊依賴） |
| `cargo test -p tw_core --offline` | ✅ **12 passed, 0 failed**（含 `baked_gongguan_tiles_meet_phase_1a_gates`：連通率 > 98%、零自交、DEM 有效、≥ 80% 可進入、Python↔Rust 種子位元級一致） |
| `cargo check --workspace --offline` | ✅ Exit 0 |
| `cargo test --workspace --offline` | ✅ Exit 0（12 passed, 0 failed） |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |

### 3. 下一階段：Phase 1B 交接待辦

1. 實作 `crates/tw_core/src/pcg_interior.rs`：依確定性種子與建築用途（超商、小吃店、住宅、商業、校舍）生成一樓騎樓、大門、樓梯間、隔間牆、對外窗與家具/小物件。
2. 實作 `crates/tw_core/src/delta_save.rs`：差異存檔讀寫，驗證重載座標誤差 `< 1e-4`。
3. 實作 `crates/tw_render/src/physics_bridge.rs` 與 `tier_config.rs`：Rapier3D 剛體同步、抓取/丟擲、50m 休眠與 Web/Mobile 降級停用小物件剛體。
4. Headless 驗收：隨機抽測 100 棟生成建築，驗證「外部街道 → 大門 → 室內所有房間」連通性 100% 可達、門窗無重疊、家具 AABB 不穿透牆體。

---

## Phase 1B：80% 室內 PCG、差異存檔與分級物理 — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **確定性室內 PCG ([crates/tw_core/src/pcg_interior.rs](crates/tw_core/src/pcg_interior.rs))：**
  - 以 `SplitMix64` PRNG 搭配 `building.seed` 確保完全確定性重生。
  - 支援矩形與 L 型多邊形最大內接空間計算、一樓騎樓（`has_arcade`）退縮與洗石子柱列、大門、樓梯間、房間隔間牆、非重疊對外窗。
  - 依建築用途配置家具與可抓取小物件（超商貨架/櫃檯/便當/珍奶、小吃店餐桌/紅圓凳、住宅沙發/床組/檯燈、校舍/商辦空間）。
  - 建立完整 `NavGraph`（街道 → 大門 → 一樓各房間 → 樓梯間 → 樓上各房間）。
- **差異存檔 ([crates/tw_core/src/delta_save.rs](crates/tw_core/src/delta_save.rs))：**
  - `DeltaStore` 僅記錄與 PCG 種子不同的位移/開關/燈光狀態，支援 `DeltaSaveV1` JSON 讀寫與套用。
- **效能分級與 Rapier3D 物理橋接：**
  - [crates/tw_render/src/tier_config.rs](crates/tw_render/src/tier_config.rs)：`PerformanceTier`（`Desktop` / `WebGpu` / `Mobile`）自動偵測與 `F8` 即時切換測試。
  - [crates/tw_render/src/physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)：鄰近 30m 內可進入建築動態生成 PCG 室內與 Rapier3D 碰撞體/剛體、`F` 抓取/放下、`G` 丟擲、`R` 開關門/燈並寫入 `ActiveDeltaStore`、>50m 剛體自動休眠、切換至 `WebGpu`/`Mobile` 自動將 `DynamicSmallProp` 改為 `RigidBody::Fixed`。

### 2. 已驗證的驗收指令與結果

| 指令 | 結果 |
| :--- | :--- |
| `cargo tree -p tw_core --offline` | ✅ 零渲染/視窗/音訊依賴 |
| `cargo test -p tw_core --offline` | ✅ **14 passed, 0 failed**（抽測 120 棟可進入建築：100% 街道→大門→全房間 BFS 連通、門窗零重疊、家具 AABB 零穿牆；差異存檔座標重載誤差 `< 1e-4`） |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 1C：動態大眾運輸、雙模式駕駛、Utility AI 與 `tw_chaos` — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **動態大眾運輸 ([crates/tw_core/src/transit_sim.rs](crates/tw_core/src/transit_sim.rs))：**
  - 依 `transit.json` 班距（尖峰/離峰）派發公車沿路線行駛、停站 dwell、準點率統計、捷運松山新店線 G07/G08 到站計數與 YouBike 2.0 借還狀態。
- **雙模式駕駛與台灣味交通 AI ([crates/tw_core/src/traffic_ai.rs](crates/tw_core/src/traffic_ai.rs))：**
  - `DrivingMode`（`Arcade` / `Simulation`）與 `VehiclePhysicsParams`（機車 125cc、計程車、公車、YouBike）。
  - `tw_chaos = 0.0`：零紅線違停、嚴守號誌與禮讓。
  - `tw_chaos = 1.0`：觸發紅線臨停（後方車輛自動側向繞道不卡死）、機車鑽車縫與待轉區群聚、公車靠站切入，並具備防死鎖淨空機制。
- **200 名 NPC Utility AI ([crates/tw_core/src/npc_utility.rs](crates/tw_core/src/npc_utility.rs))：**
  - 完整日常排程（在家 → 通勤等車 → 搭車 → 工作/上課 → 買便當 → 回家），下雨時自動撐傘（`umbrella_open = true`）並優先走騎樓。
- **客戶端載具與即時模擬 ([crates/tw_render/src/vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs))：**
  - `M` 切換街機/擬真駕駛、`Tab` 切換步行/機車/計程車/YouBike、`B` 上下鄰近公車，並即時渲染 AI 公車與 48 名代表性 NPC（含雨傘開關）。

### 2. 已驗證的驗收指令與結果

| 指令 | 結果 |
| :--- | :--- |
| `cargo tree -p tw_core --offline` | ✅ 零渲染/視窗/音訊依賴 |
| `cargo test --release -p tw_core --offline` | ✅ **15 passed, 0 failed（0.07s）**，完整 24 小時加速模擬通過：公車班次 > 100、準點率 ≥ 85%、無路口永久死鎖（`max_wait_s < 240s`）、`tw_chaos = 0.0` 零違停、`tw_chaos = 1.0` 觸發違停且成功繞道、雷陣雨期間 ≥ 150 NPC 撐傘、≥ 150 NPC 跑完完整全日循環 |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 1D：VRM 主角、擬真街拍模式、God Mode 與跨平台驗證 — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **VRM 主角與 OpenXR 預留抽象 ([crates/tw_render/src/avatar_vrm.rs](crates/tw_render/src/avatar_vrm.rs))：**
  - `AvatarSource` 偵測 `assets/cc0_packs/player_avatar.vrm|.glb`，未放置時自動生成程序化人形回退模型。
  - `XrRigAbstraction` 預留 OpenXR 頭部/雙手追蹤介面。
  - 依 `CameraViewMode` 自動切換第一人稱隱藏、第三人稱顯示。
- **第一/第三人稱與擬真街拍模式 ([crates/tw_render/src/camera_photo.rs](crates/tw_render/src/camera_photo.rs))：**
  - `V` 切換第一/第三人稱；`P` 進入街拍模式（凍結時間流速）。
  - 焦段 `24/35/50/85mm`（`1`–`4`，動態更新 `Projection::Perspective` FOV）、光圈 `f/1.4..f/16`（`[`/`]`）、濾鏡（`C`：自然 / 台北底片 / 霓虹夜景 / 黑白紀實）、時間切換（`T` +2 小時，連動日照與天空色）、天氣切換（`Y`：晴天 / 午後雷陣雨 / 梅雨 / 颱風）。
- **God Mode 除錯面板與即時 Gizmos 覆蓋層 ([crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs))：**
  - `F1` / `` ` `` 開關面板；`F2` 路網有向圖、`F3` 紅綠燈相位、`F4` PCG 室內 NavMesh、`F5` 碰撞框 Gizmos。
  - `-`/`=` 調整 `tw_chaos`（0.0~1.0）、`F6` 切換天氣、`F7` 切換時間流速、`F8` 強制切換效能分級（Desktop / WebGPU / Mobile）。
  - `F9` 捷運公館站、`F10` 台大校門口、`F11` 公館夜市一鍵傳送。
- **WASM + WebGPU 跨平台支援：**
  - 於 `main.rs`、`world_stream.rs`、`vehicle_ctrl.rs`、`avatar_vrm.rs` 對 `#[cfg(target_arch = "wasm32")]` 使用 `include_str!` 內嵌 manifest、中央公館圖磚 `tile_1_2.json` 與 `transit.json`，確保零檔案系統與零網路依賴編譯通過。

### 2. 最終全線驗收結果（Phase 0 → Phase 1D）

| 驗收指令 | 結果 |
| :--- | :--- |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（36 tiles、144 buildings 零自交、305 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染/視窗/音訊 crate） |
| `cargo test --release -p tw_core --offline` | ✅ **15 passed, 0 failed（0.07s）**（含 120 棟 PCG 驗收、差異存檔 `< 1e-4`、24 小時生態加速模擬） |
| `cargo test --workspace --offline` | ✅ **15 passed, 0 failed** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 2A：台北街景擬真精雕、GPU 快取最佳化與 Cloudflare/GitHub Pages 靜態部署 — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 擬真視覺與幀率最佳化

- **共享 GPU Handle 快取與程序化 PBR 貼圖 ([crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs))：**
  - `SharedVisualPalette` 啟動時只建一次共用單位幾何（`unit_cube`、`unit_cyl`、`unit_capsule`）與材質，消除每棟建築/物件的重複 GPU 配置，大幅減少 Draw State 切換。
  - 4 張純程式碼程序化貼圖（128×128，Repeat 取樣）：
    - `asphalt_tex`：顆粒柏油＋雙黃線＋白邊線。
    - `bus_lane_tex`：台北公車專用道紅磚柏油＋白虛線分隔。
    - `facade_tex`：台灣經典二丁掛磁磚牆面＋深色窗格與窗框（依牆長與樓層數自動 UV Repeat）。
    - `facade_emissive_tex`：與窗格對齊的夜間暖黃燈光遮罩。
  - 新增台灣街景細節：屋頂**不鏽鋼水塔**（金屬度 0.86 / 粗糙度 0.28）與女兒牆機房、路口**斑馬線**與**機車兩段式待轉區**白線、商業/超商/小吃店一樓發光招牌。
- **動態日夜窗光、雨天濕地反射、物件池雨絲與第三人稱鏡頭 ([crates/tw_render/src/camera_photo.rs](crates/tw_render/src/camera_photo.rs)、[avatar_vrm.rs](crates/tw_render/src/avatar_vrm.rs))：**
  - 黃昏/夜晚自動提升快取建築材質的 `emissive`（O(1) 更新，零記憶體配置）。
  - 梅雨/雷陣雨/颱風時將柏油與公車專用道的 `perceptual_roughness` 動態降至 `0.18–0.30` 並提高 `reflectance` 至 `0.72–0.90`，呈現濕地反光效果。
  - 固定 **140 條雨絲物件池**（`RainDrop`），依天氣切換垂直細雨 / 急驟暴雨 / 颱風斜風暴雨。
  - 第三人稱視角（`V`）將角色模型置於鏡頭前方 2.8m，提供清晰越肩漫遊視角。
- **WASM 完整 3×3 公館核心圖磚內嵌：**
  - `#[cfg(target_arch = "wasm32")]` 改為透過 `include_str!` 內嵌中央 **9 張圖磚（`tile_0_1`～`tile_2_3`）**，網頁版開箱即享公館捷運站、公館夜市、羅斯福路、新生南路與台大正門 3×3 串流。

### 2. 靜態網頁部署套件（Cloudflare Pages / GitHub Pages）

- [Cargo.toml](Cargo.toml)：新增 `[profile.wasm-release]`（`opt-level = "z"`、`lto = "thin"`、`codegen-units = 1`、`strip = "symbols"`）。
- [web/index.html](web/index.html)：滿版 `#bevy-canvas`、繁中載入畫面、WebGPU/WebGL2 支援檢測與可收合操作說明。
- [web/_headers](web/_headers)：Cloudflare Pages `application/wasm` MIME 與 immutable 長效快取標頭。
- [tools/build_web.sh](tools/build_web.sh)：一鍵建置並打包至 `dist/`，自動呼叫 `wasm-opt -Oz`（若已安裝）並檢查是否超過 Cloudflare Pages **25 MiB 單檔限制**。
- [.github/workflows/deploy-pages.yml](.github/workflows/deploy-pages.yml)：推上 `main` 即自動安裝 `wasm32-unknown-unknown`、`wasm-bindgen-cli`、`binaryen` 並部署至 GitHub Pages。

### 3. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（36 tiles、144 buildings 零自交、305 props） |
| `cargo tree -p tw_core --offline` | ✅ 零渲染/視窗/音訊依賴 |
| `cargo test --workspace --offline` | ✅ **15 passed, 0 failed（0.37s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 2B：動態車流視覺化、完整 PCG 室內建築、台北地標與即時 HUD — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **`tw_core` 純核心擴充：**
  - [road_graph.rs](crates/tw_core/src/road_graph.rs)：`RoadGraph::nearest_road_name()` 精確點到路段距離查詢（附公館捷運站 / 台大椰林大道單元測試）。
  - [traffic_ai.rs](crates/tw_core/src/traffic_ai.rs)：`VehicleWorldPose` / `ParkingHazardPose`、`vehicle_world_poses()`（台灣靠右車道偏移 + 遇違停時側向繞道偏移）、`illegal_parking_world_poses()` 與單元測試。
- **共享 GPU 材質擴充與台北地標 ([crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs))：**
  - `build_shared_palette` 移至 `PreStartup`，確保所有插件 `Startup` 系統零競態安全共用。
  - 新增**台大正門牌樓（NTU Main Gate Arch）**、**台大椰林大道（Royal Palm Blvd）**兩排椰子樹列、動脈幹道兩側**紅線禁停標線**、依 `RoadGraph::signal_phase_at` 變色的**動態紅綠燈號誌燈球**、以及夜間自動點亮的**暖橘路燈材質**。
- **物件池 AI 車流與 5 Hz 即時狀態 HUD ([crates/tw_render/src/vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs))：**
  - 預配置固定 **36 輛 AI 車輛物件池**（計程車 / 125cc 機車）＋ **12 輛紅線違停閃爍黃燈故障車物件池**（執行期零 spawn/despawn，幀率穩定）。
  - 頂部左側 5 Hz 節流 HUD 顯示：目前街道名稱、時間、天氣、載具與駕駛模式、`tw_chaos` 與效能分級。
- **完整一樓 PCG 室內視覺 ([crates/tw_render/src/physics_bridge.rs](crates/tw_render/src/physics_bridge.rs))：**
  - 重用 `SharedVisualPalette` 單位幾何與材質繪製：**室內地板、隔間牆、8 階樓梯踏階、以及透過 `resolve_asset()` 生成的多部件家具與可抓取小物件**（便當、珍奶、紅塑膠圓凳、超商貨架/櫃檯、床組、沙發）。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（36 tiles、144 buildings 零自交、305 props） |
| `cargo tree -p tw_core --offline` | ✅ 零渲染/視窗/音訊依賴 |
| `cargo test --release -p tw_core --offline` | ✅ **16 passed, 0 failed（0.06s）** |
| `cargo test --workspace --offline` | ✅ **16 passed, 0 failed（0.35s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 2C：多部件載具細節、即時 `tw_chaos` 遙測與核心測試擴充 — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **多部件程序化 AI 車輛 ([crates/tw_render/src/vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs))：**
  - 全數重用 `SharedVisualPalette` 單位幾何與材質（零重複 Mesh 配置）：
    - **台灣黃色計程車**：車身底盤 + 車廂 + 玻璃窗帶 + 發光 `TAXI` 車頂燈箱。
    - **125cc 速克達**：車身 + 前斜板手把 + 黑色坐墊。
    - **台北低底盤公車**：白底綠腰帶車體 + 側窗帶 + 前方橘色 LED 路線牌。
- **即時 `tw_chaos` 遙測 HUD**：
  - 5 Hz 狀態列新增顯示：`公車 N 輛 | 紅線臨停 M | 成功繞道 K`。
- **核心模擬測試擴充（16 → 19 項全部通過）：**
  - [crates/tw_core/src/transit_sim.rs](crates/tw_core/src/transit_sim.rs)：YouBike 借還上下界檢查、尖/離峰時段與營運視窗派車驗證。
  - [crates/tw_core/src/delta_save.rs](crates/tw_core/src/delta_save.rs)：跨多棟建築差異存檔與世界狀態（颱風、時間、`tw_chaos`、玩家座標）完整往返驗證。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0 |
| `cargo tree -p tw_core --offline` | ✅ 零渲染/視窗/音訊依賴 |
| `cargo test --release -p tw_core --offline` | ✅ **19 passed, 0 failed（0.10s）** |
| `cargo test --workspace --offline` | ✅ **19 passed, 0 failed** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 2D：YouBike 2.0 互動站點、夜間霓虹呼吸光、快速存讀檔與測試補強 — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **YouBike 2.0 互動站點 ([crates/tw_render/src/vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs))：**
  - 依 `transit.json` 生成全部 5 座 YouBike 2.0 白色底座＋黃色車柱站點，玩家於 14m 內按 `U` 即可即時向該站真實租借/歸還單車並連動車輛數與速度。
- **桌面快速存/讀檔（差異存檔整合）：**
  - 按 `K` 將當前時間、天氣、`tw_chaos`、玩家座標視角與所有已移動/開關的物件差異寫入 `saves/quick_save.json`；按 `L` 完整還原（WASM 端安全略過無檔案系統錯誤）。
- **台北夜市霓虹呼吸光 ([crates/tw_render/src/camera_photo.rs](crates/tw_render/src/camera_photo.rs))：**
  - 黃昏/夜晚時透過快取材質 O(1) 驅動 3 組招牌發光色脈動（零記憶體配置）。
- **網頁操作說明同步 ([web/index.html](web/index.html))：** 補上 `U` 租還 YouBike 與 `K`/`L` 快速存讀檔說明。
- **核心測試擴充（19 → 21 項全部通過）：**
  - [road_graph.rs](crates/tw_core/src/road_graph.rs)：`connectivity_ratio_detects_disconnected_components`。
  - [npc_utility.rs](crates/tw_core/src/npc_utility.rs)：`npcs_toggle_umbrellas_and_arcade_preference_with_weather`（晴 → 梅雨 → 晴）。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（36 tiles、144 buildings 零自交、305 props） |
| `cargo tree -p tw_core --offline` | ✅ 零渲染/視窗/音訊依賴 |
| `cargo test --release -p tw_core --offline` | ✅ **21 passed, 0 failed（0.08s）** |
| `cargo test --workspace --offline` | ✅ **21 passed, 0 failed（0.35s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 2E：人行道／導盲磚、公館捷運廣場雨庇與互動提示 HUD — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **人行道、導盲磚與捷運公館站出口雨庇 ([crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs))：**
  - 幹道兩側新增 3m 寬人行道（`sidewalk_mat`）與黃色導盲磚條帶（`tactile_yellow_mat`），全部重用共用 `unit_cube` 與快取材質。
  - 新增**捷運公館站 2/3 號出口綠帶雨庇**（台北捷運綠色頂棚＋不鏽鋼立柱）。
- **物件互動準星提示 HUD ([crates/tw_render/src/physics_bridge.rs](crates/tw_render/src/physics_bridge.rs))：**
  - 靠近可抓取物品 3.5m 內顯示 `[F] 抓取物品`；手持時顯示 `[F] 放下物品 | [G] 丟擲`；靠近門／燈具時顯示 `[R] 互動（開關門／燈）`。
- **外部 glTF 解析測試補強 ([crates/tw_core/src/procedural_fallback.rs](crates/tw_core/src/procedural_fallback.rs))：**
  - 新增 `resolves_external_gltf_when_file_present` 驗證磁碟存在 CC0 glTF 時優先回傳 `ExternalGltf`，缺失時自動回退程序化幾何。

### 2. 已驗證結果（Phase 0 → Phase 2E）

| 指令 | 結果 |
| :--- | :--- |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（36 tiles、144 buildings 零自交、305 props） |
| `cargo tree -p tw_core --offline` | ✅ 零渲染/視窗/音訊依賴 |
| `cargo test --release -p tw_core --offline` | ✅ **22 passed, 0 failed（0.06s）** |
| `cargo test --workspace --offline` | ✅ **22 passed, 0 failed（0.39s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 3A：真實 OSM 烘焙完成、紅磚人行道／磨石子貼圖、滑鼠視角與街拍快門截圖 — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **完整 `--source real` OSM 圖磚轉換 ([tools/bake_tw/bake.py](tools/bake_tw/bake.py))：**
  - 新增 `latlon_to_world()`、`osm_tags_to_usage()`、`osm_highway_to_road_class()`、`normalize_ccw()`（自動反轉順時針多邊形並過濾 `< 1 m²` 退化建築）。
  - 將真實 Overpass `osm.json`（及選填 `tdx_transit.json`）分桶烘焙為標準 `tile_{tx}_{ty}.json` 與 `transit.json`。
  - 新增端對端回歸測試 [tools/bake_tw/test_bake_real.py](tools/bake_tw/test_bake_real.py)（含退化建築過濾驗證與 `validate_baked.py` 整合驗證）。
- **台北經典 PBR 程序貼圖與滑鼠視角 ([crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs))：**
  - `build_sidewalk_brick_texture()`：台北人行道交丁紅磚＋水泥縫貼圖（128×128 Repeat）。
  - `build_terrazzo_texture()`：台灣經典**磨石子室內地板**貼圖（米灰基底＋玄武岩/白理石/赭石碎粒）。
  - 新增右鍵拖曳滑鼠視角（`AccumulatedMouseMotion`），支援水平 yaw 與垂直 pitch（限制 `[-1.25, 1.25]` rad）。
- **街拍模式快門閃白與原生 PNG 截圖 ([crates/tw_render/src/camera_photo.rs](crates/tw_render/src/camera_photo.rs))：**
  - 街拍模式中按 `Space` 或 `F12` 觸發全螢幕柔和快門閃白動畫（`ShutterFlashOverlay`）並顯示 `"✓ 已儲存街拍照片"` 提示。
  - 桌面端透過 Bevy 0.20 `Screenshot::primary_window()` + `save_to_disk` 輸出 `screenshots/vt_gongguan_NNN_XXmm.png`（WASM 端安全略過無檔案系統錯誤）。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（真實 OSM 夾具烘焙、退化多邊形過濾與 Schema 驗證全數通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（36 tiles、144 buildings 零自交、305 props） |
| `cargo tree -p tw_core --offline` | ✅ 零渲染/視窗/音訊依賴 |
| `cargo test --release -p tw_core --offline` | ✅ **22 passed, 0 failed（0.06s）** |
| `cargo test --workspace --offline` | ✅ **22 passed, 0 failed（0.40s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 3B：大氣距離霧效、洗石子／綠屋頂、公館夜市攤販群、壓力測試與一鍵啟動器 — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **根目錄一鍵啟動器 ([run_virtual_taiwan.command](run_virtual_taiwan.command))：**
  - macOS 可直接雙擊啟動（預設 Release 最佳效能模式，內建操作說明表與自動 mock 圖磚檢查）。
  - 支援參數：`--dev`（開發模式快速編譯）、`--web`（呼叫 `tools/build_web.sh` 產出 `dist/`）、`--test`（執行所有 Python 與 Rust 驗收測試）。
- **大氣距離霧效與台北經典材質 ([crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs))：**
  - 新增 `build_wash_stone_texture()`（128×128 台灣**洗石子**紋理）套用至建築女兒牆與機房。
  - 新增**綠色 PU 防水屋頂墊層**於水塔下方、**公館夜市 8 座紅藍棚架攤販群**（附不鏽鋼攤車與夜間暖黃吊燈）。
  - 鏡頭掛載 `DistanceFog`，隨天氣（晴天 / 梅雨 / 午後雷陣雨 / 颱風）與 `TierConfig::view_distance_m` 動態調整霧色與能見度範圍。
- **效能壓力測試 ([crates/tw_core/src/npc_utility.rs](crates/tw_core/src/npc_utility.rs))：**
  - 新增 `stress_test_500_npcs_and_120_vehicles`：500 名 NPC + 120 輛 AI 車輛（`tw_chaos = 0.8`、含颱風天候）連續 1,000 ticks，確認零 NaN、無死鎖（`max_wait_s < 240s`）且 500/500 NPC 正確撐傘。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command` | ✅ Exit 0（已設 executable） |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0 |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（36 tiles、144 buildings 零自交、305 props） |
| `cargo tree -p tw_core --offline` | ✅ 零渲染/視窗/音訊依賴 |
| `cargo test --release -p tw_core --offline` | ✅ **23 passed, 0 failed（0.07s）** |
| `cargo test --workspace --offline` | ✅ **23 passed, 0 failed（0.35s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 3C：雙模式慣性傾角駕駛、公車站牌 ETA 倒數、黃金時刻光影與遠景台北 101 — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **`tw_core` 公車到站 ETA 與雙模式物理驗證：**
  - [transit_sim.rs](crates/tw_core/src/transit_sim.rs)：新增 `StopEtaInfo` 與 `TransitSimulator::nearest_stop_eta()`（含 `nearest_stop_eta_returns_approaching_bus_countdown` 單元測試）。
  - [traffic_ai.rs](crates/tw_core/src/traffic_ai.rs)：新增 `vehicle_physics_params_differentiate_arcade_and_simulation` 單元測試。
- **遠景台北 101 天際線與黃金時刻光影 ([crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs))：**
  - 東北信義方位 `(1780, 12, -1620)` 新增 8 節漸縮式**台北 101 剪影**＋尖塔＋紅色航空警示燈（完全重用共用單位幾何與材質）。
  - `DirectionalLight::color` 隨太陽仰角動態切換：晨昏暖琥珀黃金時刻、正午清透日光、深夜冷藍月光。
- **雙模式慣性／傾角駕駛物理與即時時速／公車 ETA HUD ([world_stream.rs](crates/tw_render/src/world_stream.rs)、[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs))：**
  - 騎乘機車／計程車／YouBike 時，依 `VehiclePhysicsParams::for_vehicle(kind, driving_mode)` 套用真實加減速、滑行阻尼與轉向速率；機車與 YouBike 轉彎自動產生 `±0.14 rad` 壓車傾角。
  - 5 Hz 狀態列新增即時 `km/h` 時速表；靠近公車站牌 32m 內自動顯示第三行即時到站倒數（`站牌：…｜XX 路 約 NN 秒進站（按 B 上車）`）。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0 |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（36 tiles、144 buildings 零自交、305 props） |
| `cargo tree -p tw_core --offline` | ✅ 零渲染/視窗/音訊依賴 |
| `cargo test --release -p tw_core --offline` | ✅ **25 passed, 0 failed（0.06s）** |
| `cargo test --workspace --offline` | ✅ **25 passed, 0 failed（0.35s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 3D：第一人稱載具龍頭視角、台北盆地雲層、雙層室內探索與羅盤 HUD — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **第一人稱載具龍頭與儀表群 ([crates/tw_render/src/vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs))：**
  - 新增 `VehicleCockpitRig`（手把橫桿、雙後照鏡、琥珀色數位儀表條，全數重用共用幾何與材質）。
  - 僅在第一人稱、非街拍模式且騎乘機車 / YouBike / 計程車時顯示。
  - 5 Hz 狀態列新增 **8 方位羅盤**（`北 N / 東北 NE / ...`）與**即時海拔高度**。
- **台北盆地流動雲層 ([crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs))：**
  - 固定 **24 朵低面數雲層物件池**（`BasinCloud`），隨天氣加速飄移（颱風風速 ×5.5）。
  - 雲色隨日照與天氣動態染色（晨昏晚霞玫瑰金、雷雨／颱風厚重烏雲、深夜冷灰藍）。
- **多樓層室內探索 ([crates/tw_core/src/pcg_interior.rs](crates/tw_core/src/pcg_interior.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[world_stream.rs](crates/tw_render/src/world_stream.rs))：**
  - `tw_core::pcg_interior::InteriorLayout::stairwell_at()` 查詢與單元測試。
  - 鄰近可進入建築渲染擴充至 **1F + 2F 雙層完整室內**（地板、隔間牆、門窗、樓梯、多部件家具），玩家可用 `PageUp` / `PageDown`（或 `Z`）上下樓探索。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0 |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（36 tiles、144 buildings 零自交、305 props） |
| `cargo tree -p tw_core --offline` | ✅ 零渲染/視窗/音訊依賴 |
| `cargo test --release -p tw_core --offline` | ✅ **26 passed, 0 failed（0.06s）** |
| `cargo test --workspace --offline` | ✅ **26 passed, 0 failed（0.36s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 3E：即時 FPS 監控、台大傅鐘、外牆冷氣機、晴夜星空與步行起伏 — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **God Mode 即時 FPS / 幀時間監控 ([crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs))：**
  - 以平滑移動平均計算 `smoothed_fps` 與 `frame_ms`（零額外 crate 依賴、完全相容 WASM），顯示於 `F1` God Mode 面板標題列。
- **台大傅鐘、外牆冷氣室外機、晴夜星空與步行起伏 ([crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs))：**
  - 新增**台大傅鐘涼亭**地標（四柱＋紅磚屋頂＋銅鐘）位於椰林大道 `(580, -1134)`。
  - 超商／小吃店／商業建築外牆 2–4F 新增經典**冷氣室外機**（重用 `unit_cube` + `rooftop_tank_mat`）。
  - 固定 **48 顆晴夜星空物件池**（`NightStar`），僅在晴朗深夜（`day_factor < 0.12 && Sunny`）自動顯現。
  - 步行時加入柔和頭部微幅起伏（`±0.045m`）；騎乘載具或靜止時自動歸零。
- **`tw_core` 空間查詢 ([crates/tw_core/src/road_graph.rs](crates/tw_core/src/road_graph.rs))：**
  - 新增 `point_in_polygon()`（even-odd ray-casting）與凹 L 型多邊形單元測試。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0 |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（36 tiles、144 buildings 零自交、305 props） |
| `cargo tree -p tw_core --offline` | ✅ 零渲染/視窗/音訊依賴 |
| `cargo test --release -p tw_core --offline` | ✅ **27 passed, 0 failed（0.06s）** |
| `cargo test --workspace --offline` | ✅ **27 passed, 0 failed（0.34s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 4：天體日月軌道、室內建築辨識、捷運 G07 即時狀態、互動回饋 Toast 與發布文件 — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **`tw_core` 建築空間查詢 ([crates/tw_core/src/road_graph.rs](crates/tw_core/src/road_graph.rs))：**
  - 新增 `BuildingHit` 與 `find_building_at()`（使用 `point_in_polygon` 判斷玩家所在建築與用途）。
- **天體日月圓盤軌道 ([crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs))：**
  - 新增 `CelestialDisc`：白天呈暖金太陽沿天弧移動，入夜轉為冷銀月亮，颱風暴雨自動隱沒。
- **室內建築／樓層辨識與捷運 G07 公館站 HUD ([crates/tw_render/src/vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs))：**
  - 進入建築內自動顯示 `室內：[名稱] ([用途]) XF/YF`；接近公館捷運廣場 38m 內顯示松山新店線 G07 站今日進站班次。
- **物件互動回饋 Toast ([crates/tw_render/src/physics_bridge.rs](crates/tw_render/src/physics_bridge.rs))：**
  - 抓取、放下、丟擲物品與開關門／燈時，顯示 1.8 秒中文確認訊息（`已抓取物品`／`已開門`／`已關燈`／`已丟擲物品（已記錄差異存檔）`）。
- **專案總覽文件 ([README.md](README.md))：**
  - 完整收錄快速啟動（`run_virtual_taiwan.command`）、架構表、按鍵一覽、GitHub Pages / Cloudflare Pages 部署、CC0 資產與真實 OSM 烘焙教學、以及所有驗收指令。

### 2. 最終總驗收成績單（Phase 0 → Phase 4）

| 驗收指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0 |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（36 tiles、144 buildings 零自交、305 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊 crate） |
| `cargo test --release -p tw_core --offline` | ✅ **27 passed, 0 failed（0.07s）**（含 24 小時生態模擬、500 NPC + 120 車輛壓力測試、120 棟 PCG 連通、差異存檔 `< 1e-4`） |
| `cargo test --workspace --offline` | ✅ **27 passed, 0 failed（0.50s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 5：2.56 km × 2.56 km 大台北南區擴張、靜態網格合批與 O(1) 效能重構 — ✅ 已完成

**完成日期：** 2026-12-27

### 1. 世界版圖擴張（面積放大 2.78×）

- **10×10 標準圖磚（`2560m × 2560m`，100 張圖磚、400 棟建築、795 件街景物件）**（[tools/bake_tw/bake.py](tools/bake_tw/bake.py)）：
  - **路網擴張**：新增水源快速道路、復興南路二段、和平東路二段、師大路／浦城街、萬隆街、景美溪河濱自行車道、大安森林公園南側等 10×10 具名路網（100% 強連通）。
  - **大眾運輸擴張**：6 條公車路線（`236`、`251`、`606`、`74`、`和平幹線`、`復興幹線`）、捷運松山新店線 4 站（`G06 萬隆`、`G07 公館`、`G08 台電大樓`、`G09 古亭`）、**10 座 YouBike 2.0 站點**。
  - **新風景地標**（[world_stream.rs](crates/tw_render/src/world_stream.rs)）：景美溪／新店溪南側水岸水面、台大醉月湖、大安森林公園南側樹林，並更新公館／台大／夜市／傅鐘／台北 101 座標至新中心 `(640, -1152)`。
  - **擴充 God Mode 傳送**（[tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：`F9–F11`（捷運公館站／台大校門口／公館夜市）、`Shift+F9–F11`（師大夜市／景美溪河濱／大安森林公園）。
  - **AI 車流擴容**：物件池由 36 提升至 **48 輛**多部件 AI 車輛（零執行期 spawn/despawn）。

### 2. 效能與精緻度重構

- **靜態網格合批（`MeshBatchBuilder`）**（[world_stream.rs](crates/tw_render/src/world_stream.rs)）：
  - 每張圖磚內依材質合批：同用途建築外殼合批為 1 個 Mesh、斑馬線與待轉區合批為 1 個、人行道合批為 1 個、紅線合批為 1 個、導盲磚合批為 1 個、綠屋頂墊層合批為 1 個、女兒牆合批為 1 個、外牆冷氣室外機合批為 1 個（單張圖磚 Entity 與 Draw Call 大幅下降 > 75%）。
- **常駐材質快取（`PropMaterialCache`）**：跨圖磚串流／卸載不再重複建立或洩漏 `StandardMaterial` Handle。
- **O(1) 空間鄰域掃描**：
  - [physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)：`stream_nearby_interiors` 改為 **4 Hz 節流＋僅掃描玩家周圍 3×3 圖磚**（取代掃描全部 100 張圖磚）。
  - [main.rs](crates/tw_render/src/main.rs)：`sync_debug_world_snapshot` 改為僅輸出玩家周圍 3×3 圖磚 Gizmos。

### 3. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（**100 tiles、400 buildings 零自交、795 props**、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 零渲染／視窗／音訊依賴 |
| `cargo test --release -p tw_core --offline` | ✅ **27 passed, 0 failed（0.08s）** |
| `cargo test --workspace --offline` | ✅ **27 passed, 0 failed（0.42s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |

### 3. 後續精雕建議（Next Quality Pass）

1. **真實圖資烘焙**：以 `--source real --input-dir` 匯入真實公館 OSM、國土測繪 20m DEM 與 TDX 公車/YouBike 數據，取代目前的合成展示資料。
2. **視覺寫實度升級**：放入 CC0 glTF/VRM 資產至 `assets/cc0_packs/`（繁體中文招牌貼圖、柏油 PBR 法線/粗糙度、雨天積水反射、夜間霓虹點光源與窗光、體積雨滴/颱風風場粒子與空間環境音效）。
3. **擬真街拍後製 Shader**：加入真實景深（Bokeh DoF）、色彩分級 LUT 與 PNG 截圖輸出。

---

## Phase 6：北北基桃宜全區擴張（400×320 = 128,000 圖磚／102.4 km × 81.92 km）— ✅ 已完成

**完成日期：** 2026-12-27

### 1. 本階段新增/實作項目

- **區域座標框架與確定性隨選圖磚合成器（[crates/tw_core/src/world_region.rs](crates/tw_core/src/world_region.rs)）：**
  - 涵蓋 **台北市、新北市、基隆市、桃園市、宜蘭縣** 共 **400 × 320 = 128,000 張標準 256m 圖磚（102.4 km × 81.92 km，1:1 真實比例）**，原點 SW 角為 `(24.6200°N, 121.1200°E)`。
  - 將既有高精度離線烘焙的 **10×10 公館～台大～師大圖磚（100 張、400 棟建築、795 街景物件）** 無縫錨定於區域圖磚座標 `[160, 166]`（世界偏移 `[40960m, 42496m]`）。
  - 內建 **14 大五縣市生活圈中心（`DISTRICT_HUBS`）**（公館／台大、台北 101 信義、台北車站、陽明山、板橋新板特區、淡水老街、九份山城、新店碧潭、基隆港廟口、桃園國際機場、桃園車站／中壢、礁溪溫泉、宜蘭市、羅東夜市）與 `county_and_district_at()` 行政區判斷。
  - 解析地形模型 `regional_elevation_m()`：平滑呈現台北盆地、桃園台地、蘭陽平原、陽明山／大屯山系、雪山山脈、九份山城與台灣海峽／基隆北海岸／太平洋海岸線（海域低於 `0.0m`）。
  - `generate_regional_tile(tx, ty)`：確定性 `SplitMix64` 生成符合 `TileV1` 契約的圖磚（海域為裸露海床、陸地具跨邊界對齊的雙向路網確保 3×3 縫合連通率 `> 98%`、CCW 建築 100% 可進入、不重複 `osm_id` 高位區段、合法 `manifest.json` 街景物件）。
- **分層串流與動態海平面（[crates/tw_render/src/world_stream.rs](crates/tw_render/src/world_stream.rs)）：**
  - `WorldTileStore` 拆分 `prebaked_tiles`（100 張公館精雕圖磚）與 `generated_cache`（上限 **64 張**，自動驅逐最遠圖磚以控制記憶體）。
  - `sample_elevation()` 在未快取時平滑回退至 `regional_elevation_m()`。
  - 新增 `OceanFollower`（`Y = 0.0m` 大尺度海面隨玩家移動，淡水／基隆港／九份／宜蘭／桃園沿海皆可見海平線）。
  - 公館／台大／夜市／傅鐘／醉月湖／大安森林公園／台北 101 地標、出生點、盆地遠景環山皆對齊真實區域座標；`BasinCloud` 雲層與 `NightStar` 星空隨玩家位置動態環繞。
- **跨五縣市一鍵傳送（[crates/tw_debug/src/lib.rs](crates/tw_debug/src/lib.rs)）：**
  - 擴充至 **9 個跨五縣市傳送點**：
    - `F9` / `F10` / `F11`：台北市（捷運公館站／台大校門口／台北 101 信義區）
    - `Shift+F9` / `Shift+F10` / `Shift+F11`：新北市（淡水老街／板橋新板特區／九份山城）
    - `Alt+F9` / `Alt+F10` / `Alt+F11`：基隆港廟口／桃園國際機場／宜蘭縣羅東夜市
- **跨區 HUD、室內串流與光影跟隨（[vehicle_ctrl.rs](crates/tw_render/src/vehicle_ctrl.rs)、[physics_bridge.rs](crates/tw_render/src/physics_bridge.rs)、[main.rs](crates/tw_render/src/main.rs)、[camera_photo.rs](crates/tw_render/src/camera_photo.rs)）：**
  - `transit.json`（公車路線、站牌、捷運出入口、YouBike 2.0）與 200 名 NPC 位置自動偏移至公館真實區域座標。
  - 5 Hz HUD 即時顯示 `{縣市}・{行政區／地標}`（公館周邊附加路名）。
  - `physics_bridge.rs` 與 `main.rs` 統一透過 `store.get_tile()` 讀取，任意縣市的生成建築皆支援 2 層 PCG 室內與 Rapier3D 物理／Gizmos。
  - `DirectionalLight` 陰影目標、`CelestialDisc` 日月圓盤與 `NightStar` 星空全程跟隨玩家，確保 102.4 km 全域光影銳利。

### 2. 已驗證結果

| 指令 | 結果 |
| :--- | :--- |
| `bash -n run_virtual_taiwan.command && bash -n tools/build_web.sh` | ✅ Exit 0 |
| `python3 tools/bake_tw/test_bake_real.py` | ✅ Exit 0（多圖磚真實 OSM 烘焙與驗證通過） |
| `python3 tools/bake_tw/validate_baked.py` | ✅ Exit 0（100 tiles、400 buildings 零自交、795 props、`transit.json`、`manifest.json`） |
| `cargo tree -p tw_core --offline` | ✅ 僅依賴 `serde`、`serde_json`、`thiserror`（零渲染／視窗／音訊依賴） |
| `cargo test --release -p tw_core --offline` | ✅ **30 passed, 0 failed（0.83s）**（新增 3 項 `world_region` 跨五縣市地形／海域／3×3 縫合連通測試） |
| `cargo test --workspace --offline` | ✅ **30 passed, 0 failed（0.46s）** |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | ✅ Exit 0（零警告、零錯誤） |
| `cargo check --target wasm32-unknown-unknown -p tw_render --offline` | ✅ Exit 0（零警告、零錯誤） |
