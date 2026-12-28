#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT_DIR"

MODE="${1:-release}"

if [[ ! -f "assets/baked_tiles/tile_1_2.json" ]]; then
  echo "[VirtualTaiwan] 找不到圖磚資料，自動烘焙公館～台大 mock 圖磚..."
  python3 tools/bake_tw/bake.py --source mock
fi

case "$MODE" in
  --dev)
    echo "[VirtualTaiwan] 以開發模式啟動（編譯較快）..."
    exec cargo run -p tw_render
    ;;
  --web)
    echo "[VirtualTaiwan] 建置靜態網頁版 (dist/)..."
    exec ./tools/build_web.sh
    ;;
  --test)
    echo "[VirtualTaiwan] 執行完整自動化驗收測試..."
    python3 tools/bake_tw/test_bake_real.py
    python3 tools/bake_tw/test_validate_map.py
    python3 tools/bake_tw/validate_baked.py
    cargo test --release -p tw_core --offline
    cargo clippy --workspace --all-targets --offline -- -D warnings
    echo "[VirtualTaiwan] 所有自動化驗收通過！"
    exit 0
    ;;
  --help|-h)
    cat <<EOF
Virtual Taiwan (虛擬台灣) 快速啟動器

用法:
  ./run_virtual_taiwan.command          # 預設：以最佳效能 Release 模式啟動桌面版（也可直接雙擊）
  ./run_virtual_taiwan.command --dev    # 開發模式啟動（編譯較快）
  ./run_virtual_taiwan.command --web    # 打包靜態網頁版 dist/（Cloudflare / GitHub Pages）
  ./run_virtual_taiwan.command --test   # 執行所有 Python 與 Rust 自動化驗收
EOF
    exit 0
    ;;
  *)
    cat <<EOF
============================================================
  Virtual Taiwan 虛擬台灣 — 全台灣街景與地形
============================================================
  N             : 全台旅行選單
  WASD / 方向鍵 : 移動   | Q / E / 右鍵拖曳 : 轉向與視角
  Shift         : 加速   | V : 切換第一 / 第三人稱
  P             : 擬真街拍 (1-4 焦段 / [/] 光圈 / C 濾鏡 / T 時間 / Y 天氣 / / 長曝光 / Space 拍照)
  M             : 街機 / 擬真駕駛 | Tab : 切換載具 | B : 上下公車 | U : 租還 YouBike
  F / G / R     : 抓放 / 丟擲 / 開關門燈 | K / L : 快速存讀檔
  F1 / \`        : God Mode (F2-F5 覆蓋層 / - = tw_chaos / F8 效能分級)
  跨縣市傳送    : F9-F11 台北(公館/台大/101) | Shift+F9-F11 新北(淡水/板橋/九份) | Alt+F9-F11 基隆/桃機/羅東
============================================================
[VirtualTaiwan] 正在以 Release 模式啟動（首次編譯約需 1~2 分鐘）...
EOF
    exec cargo run --release -p tw_render
    ;;
esac
