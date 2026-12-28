# Virtual Taiwan (虛擬台灣) — 開發憲法 (`AGENTS.md`)

本文件定義《Virtual Taiwan》專案的不可妥協規範、架構邊界、禁止事項與常用自動化驗收指令。所有參與開發的工程師與 AI Agent 必須嚴格遵守。

## 1. 核心規範 (Non-Negotiables)

1. **100% Code-First（純程式碼優先）：**
   - 遊戲本體採用 **Rust + Bevy 0.20 (ECS) + Rapier3D (`bevy_rapier3d` 0.37)**。
   - 所有場景規則、UI、建築生成規則、物理參數與資產映射一律以 Rust 程式碼或純文字檔（JSON / TOML）定義，確保所有變更皆可透過 Git Diff 與自動化測試驗證。
   - 嚴禁建立或提交任何二進位場景檔。

2. **純模擬核心與渲染徹底解耦：**
   - `crates/tw_core` **嚴禁依賴任何渲染、視窗或音訊 crate**（不可直接或間接引入 `bevy_render`、`bevy_winit`、`wgpu`、`cpal`、`rodio`）。
   - 所有核心模擬邏輯（路網、大眾運輸、PCG 室內、差異存檔、交通 AI、Utility AI、程序化回退）必須能在無畫面環境下透過 `cargo test -p tw_core` 毫秒級驗證。
   - 每次新增或修改 `tw_core` 依賴後，必須以 `cargo tree -p tw_core` 確認未污染渲染/音訊相依性。

3. **100% 離線與輕量化：**
   - 遊戲執行期零外部 API 依賴。
   - 所有台灣圖資（OSM、國土測繪 20m DEM、TDX）皆由 `tools/bake_tw/`（Python）離線烘焙為 `256m × 256m` 標準圖磚並通過 Schema 驗證。
   - 總專案與建置產物體積需控制在 1 GB 以內。

4. **CC0 資產清單 + 程序化回退 (Procedural Fallback)：**
   - 所有 3D 模型與材質統一由 `assets/manifest.json`（對應 `contracts/manifest_v1.schema.json`）管理。
   - 當 `assets/cc0_packs/` 尚未放置對應 glTF 檔案時，必須依 manifest 內的 `aabb_m` 與 `fallback` 描述自動生成程序化幾何體（白模/色塊），保證專案任何時候皆可零錯誤編譯與運行。

5. **跨平台與效能分級 (`TierConfig`)：**
   - 支援原生桌面（Windows/macOS/Linux）與 **WASM + WebGPU**，架構預留 OpenXR 相機與輸入抽象層。
   - 偵測到 WebGPU 或行動端時自動關閉非關鍵小物件剛體物理、縮短視距並降低陰影解析度。
   - 桌面端啟用完整物理互動（抓取/碰撞/丟擲），並對距離玩家超過 50m 的剛體自動休眠（Sleep）。

## 2. 禁止事項 (Forbidden Practices)

- 嚴禁擅自簡化核心規格（80% 室內 PCG、差異存檔、`tw_chaos` 0.0~1.0、雙模式駕駛、Utility AI、街拍模式、God Mode）。
- 嚴禁在 `crates/tw_core` 引入任何渲染、視窗、輸入或音訊依賴。
- 嚴禁註解測試、跳過驗證、寫死假資料（Stub）來繞過驗收門檻。
- 嚴禁在未通過該階段 Headless 測試與 `cargo clippy --workspace --all-targets -- -D warnings` 前宣稱階段完成。
- 嚴禁建立二進位場景檔或依賴執行期網路請求。

## 3. 跨語言資料契約 (`contracts/`)

所有 Python ↔ Rust 資料交換格式皆以 JSON Schema (Draft 2020-12) 定義並對應至 `crates/tw_core/src/contracts.rs`：

| Schema 檔案 | 用途 | 對應 Rust 結構 |
| :--- | :--- | :--- |
| `contracts/tile_v1.schema.json` | 256m×256m 圖磚（地形、路網、建築、騎樓） | `tw_core::contracts::TileV1` |
| `contracts/transit_v1.schema.json` | 公車/捷運路線、站牌、班距與 YouBike 站點 | `tw_core::contracts::TransitV1` |
| `contracts/manifest_v1.schema.json` | CC0 資產清單與程序化回退規格 | `tw_core::contracts::AssetManifestV1` |
| `contracts/delta_save_v1.schema.json` | 玩家差異存檔 | `tw_core::contracts::DeltaSaveV1` |

## 4. 常用開發與驗收指令

```bash
# 核心模擬無畫面單元測試（每次修改程式碼後必跑）
cargo test -p tw_core

# 確認 tw_core 零渲染/視窗/音訊依賴
cargo tree -p tw_core

# 檢查整個 Workspace 編譯與測試
cargo check --workspace
cargo test --workspace

# 靜態檢查（零警告門檻）
cargo clippy --workspace --all-targets -- -D warnings

# 烘焙圖磚 Schema 驗證（Phase 1A+）
python3 tools/bake_tw/validate_baked.py

# WebGPU 目標編譯檢查（Phase 1D）
cargo check --target wasm32-unknown-unknown -p tw_render

# 24 小時無畫面加速模擬測試（Phase 1C）
cargo test --release -p tw_core
```

## 5. 分階段路線圖

- **Phase 0：** Workspace 骨架、`AGENTS.md`、`contracts/`、`assets/manifest.json`、`tw_core::contracts` 與程序化回退。
- **Phase 1A：** `tools/bake_tw` 離線烘焙（`--source mock|real`）與公館 1.5km 3×3 圖磚串流。
- **Phase 1B：** 80% 室內 PCG、差異存檔與 Rapier3D 分級物理（50m 休眠）。
- **Phase 1C：** 動態大眾運輸、雙模式駕駛、Utility AI 與 `tw_chaos` 24 小時模擬驗證。
- **Phase 1D：** VRM 主角、擬真街拍模式、God Mode 覆蓋層與 WASM/WebGPU 目標驗證。
