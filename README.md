日本語 | [English](README.en.md)

# QuteBee-Debug

**QuteBee-Debug** は、NEC **PC-9801VX21** エミュレータ **QuteBee** をベースに、動的解析・自動操作・リモートデバッグ機能を追加したクロスプラットフォーム・エミュレータデバッガです。

> ベースエミュレータ（V30 / 80286・最大 14.6 MB メモリ・GDC/GRCG/EGC・FDD/HDD・PC-9801-86 音源・MPU-PC98II MIDI/SoundFont2・`egui` GUI）の基本仕様や ROM 構成の詳細は、ベースプロジェクト **QuteBee** のドキュメントを参照してください。

## デモ動画

[![QuteBee-Debug デモ動画](./QuteBee-Debug_demo.jpg)](https://youtu.be/0P2OB_qKBds)

- **[YouTube デモ動画: `06_mouse_figure8_plot.py`](https://youtu.be/0P2OB_qKBds)**
  MS-DOS 起動から `mouse_test.img` の FDD ホットスワップ、`MDEMO.EXE` の起動、640KB RAM 差分スキャンによるバスマウス座標アドレスの自動特定、フィードバック制御による 8 の字プロットまでを GUI ライブ実行（FreeRun）で自動化するデモです。

## 主な追加機能（QuteBee からの拡張）

### 1. Headless (FFI) と GUI (IPC) の統一セッション API

- **Headless 実行（`QuteBee.headless`）**: `qutebee-ffi` 共有ライブラリ（C ABI）を Python から直接呼び出し、画面描画なしの高速オフスクリーン実行・バッチ解析が可能です。
- **GUI リモート制御とハンドオフ（`QuteBee.launch_gui` / `QuteBee.attach_gui`）**: `qutebee-debug` GUI のローカル IPC サーバ（Unix ドメインソケット / `127.0.0.1` TCP + 認証トークン）へ接続し、スクリプトによる自動操作と人間による対話操作（FreeRun ↔ Pause）をシームレスに切り替えられます。
- **非破壊・決定論的実行**: ディスクへのホスト側書き込みを行わない CoW 読み取り専用モード（`--disk-readonly` / `disk_readonly=True`）や固定 RTC（`--deterministic-rtc`）により、再現性の高い解析が可能です。

### 2. Rust ネイティブの動的解析・デバッグエンジン（`qutebee-debug`）

- **ブレークポイント / ウォッチポイント**:
  - 実行ブレーク（`CS:IP` / 物理アドレス）
  - メモリウォッチポイント（物理アドレス範囲の Read / Write / ReadWrite）
  - I/O ポートブレーク（ポート範囲・R/W・C-Bus スロット指定）
  - ソフトウェア割り込み（`INT` 番号および `AH` / `AX` フィルタ）、ハードウェア IRQ
- **高速リングバッファトレース**: `EXEC`（命令実行）・`IO`（I/O ポート）・`INT`（割り込み / IRQ）・`DMA` を Rust 側で記録・取得可能。
- **CPU / メモリ操作と逆アセンブル**:
  - 16-bit レジスタ / FLAGS の読み書き、単一命令ステップ（Step Into）・ステップオーバー（`CALL` / `INT` / `REP`）
  - 物理アドレスおよび `SEG:OFF` でのメモリ読み書き、バイト列（マスク対応）・CP932（Shift_JIS）文字列検索
  - `iced-x86` ベースの 16-bit x86 / 80286 + NEC V30 逆アセンブラ
- **キャプチャ & 決定論的入出力**:
  - テキスト VRAM（UTF-8 デコード）読み取り、フレームバッファの PNG/PPM 保存、48 kHz ステレオ WAV 録音（`AudioRecorder`）、`FrameArchive` リングバッファ、FDD ホットスワップ、キーボード / マウス入力注入

### 3. PC-98 バスマウス自動探索・フィードバック制御（`mouse_helper`）

- **RAM 差分スキャン（`find_mouse_xy_addresses`）**: 640 KB メモリを差分スキャンし、ゲストプログラムが保持しているマウス `(x, y)` 座標の物理アドレスを自動発見します。
- **補助探索手段**: マウス I/O ポート（`0x7FD9`–`0x7FDF`）の読み取り元トレース（`trace_mouse_port_readers`）、フレームバッファ / TVRAM の微小移動差分によるカーソル位置検出（`detect_cursor_by_diff`）、`INT 33h` 読み取りに対応。
- **座標指定操作（`move_mouse_to` / `click_at`）**: 発見した座標リーダーを用いたクローズドループ制御で、相対移動のみの PC-98 バスマウスを任意の画面座標へ収束・クリックできます。

### 4. GDB Remote Serial Protocol (RSP) サーバ

- Python 標準ライブラリのみで動作する `i8086`（16-bit Real Mode）対応 GDB RSP サーバ（`qutebee-gdb-rsp` / `python3 -m qutebee_debug.gdb_rsp`）を搭載。
- **GNU GDB**・**Ghidra Debugger**・**IDA Pro**・**Radare2 / Rizin** から接続でき、Headless / GUI / 起動中 GUI へのアタッチ（`--attach`）のすべてに対応します。

### 5. AI エージェント向け MCP サーバ

- JSON-RPC 2.0 over stdio（MCP `2025-03-26` / `2024-11-05`）準拠の外部依存ゼロ MCP サーバ（`qutebee-mcp` / `python3 -m qutebee_debug.mcp_server`）を提供。
- セッション管理、フレーム/命令ステップ、インライン PNG スクリーンショット、UTF-8 テキスト画面読み取り、キーボード/マウス制御、FDD 操作、レジスタ/メモリ読み書き・検索、逆アセンブル、ブレークポイント、トレースの計 **24 ツール** を公開しています。

### 6. GUI デバッグ操作と拡張 CLI

- `egui` GUI に **Pause / Resume / Step Frame / Step Instruction** 操作および IPC 接続状態インジケータを追加。
- 既存の `-c/--config`・`-a/--autostart` に加え、IPC・解析向けの CLI オプションを追加しています。

## アーキテクチャ

| パス | クレート / パッケージ | 役割 |
|---|---|---|
| `src-core/` | `qutebee-core` | ヘッドレス・決定論的 PC-9801 コア（`ExecutionObserver`・`SystemSnapshot`・`FrameOutput`） |
| `src-debug/` | `qutebee-debug` | ブレークポイント・トレース・逆アセンブラ・メモリ検索・`FrameArchive`・IPC プロトコル |
| `src-ffi/` | `qutebee-ffi` | C ABI 共有ライブラリ（`libqutebee_ffi.{dylib,so}` / `qutebee_ffi.dll`、`include/qutebee_ffi.h`） |
| `src-gui/` | `qutebee-gui` (`qutebee-debug`) | `egui` デスクトップ GUI + デバッグ操作 UI + ローカル IPC サーバ |
| `python/` | `qutebee_debug` | Python 3 バインディング（標準ライブラリのみ、NumPy / Pillow は任意高速化）、`mouse_helper`、GDB RSP、MCP サーバ |

## クイックスタート

### 1. ROM・設定ファイルの準備（同梱代替 ROM セット＆実機 ROM 差し替え）

本リポジトリにはクリーンルーム実装の代替 ROM セット（**QB-BIOS Rom Set**）が `qb-bios/` に同梱されており、`config.example.toml` のデフォルトとして設定されています（GUI で `config.toml` 未作成のまま初回起動した場合も `qb-bios/` を自動検出します）。実機 NEC ROM を用意しなくても FreeDOS(98) やパッチ適用済み NEC MS-DOS をすぐに起動できます。

プロプライエタリな実機 NEC PC-9801 ROM や SoundFont (`.sf2`)、MS-DOS ディスクイメージは同梱されていません。実機 N88-BASIC(86) や厳密な実機 ROM 互換性が必要な場合は、設定画面または `config.toml` でご自身の環境から用意した ROM ダンプに差し替えてください。

| デフォルトファイル (`qb-bios/`) | サイズ | 役割 |
|---|---|---|
| `qb_bios.rom` (`bios.rom`) | 96 KB (`0x18000`) | 必須（システム BIOS） |
| `qb_itf.rom` (`itf.rom`) | 32 KB (`0x08000`) | 必須（ITF ROM） |
| `qb_font.rom` (`font.rom`) | 288,768 バイト (`0x46800`) | 推奨（日本語フォント表示に必要） |
| `qb_sound.rom` (`sound.rom`) | 16 KB (`0x04000`) | 任意（PC-9801-26K / 86 互換サウンド ROM） |
| `sasi.rom` *（ユーザー用意）* | 4 KB (`0x01000`) | 任意（省略時は内蔵スタブを使用） |
| `2608_*.wav` *（ユーザー用意）* | WAV 6 ファイル | 任意（`sound_rom` / `bios_rom` と同フォルダから OPNA リズム音源を自動検出） |

```bash
cp config.example.toml config.toml
# 必要に応じて config.toml 内の fd0 / hd0 や実機 ROM パスなどを編集
```

### 2. ビルド（Rust）

Python SDK から FFI および GUI を利用するため、`qutebee-ffi` と `qutebee-gui` をビルドします。

```bash
cargo build --release -p qutebee-ffi -p qutebee-gui
```

### 3. Python 環境のセットアップ（任意）

`qutebee_debug` は外部パッケージ不要で動作します（Python 3.10 以上）。`PYTHONPATH=python` でそのまま実行するか、editable インストールします。

```bash
# そのまま利用する場合
PYTHONPATH=python python3 -c "import qutebee_debug; print(qutebee_debug.__file__)"

# パッケージとしてインストールする場合（CLI エントリポイント qutebee-gdb-rsp / qutebee-mcp も登録されます）
pip install -e ./python

# RAM スキャンや画像処理の高速化を有効にする場合（任意）
pip install -e "./python[media]"
```

### 4. Python からの利用例

```python
from qutebee_debug import QuteBee, StopReason

with QuteBee.headless(
    "config.toml",
    deterministic_rtc=(1995, 1, 1, 0, 0, 0),
    disk_readonly=True,
    skip_sf2=True,
) as emu:
    # INT 21h AH=3Dh (ファイルオープン) にブレークポイントを設定
    bp_id = emu.breakpoints.add_soft_int(0x21, ah=0x3D)
    res = emu.run_until_break(max_frames=1800, render=False)
    if res.stop_reason == StopReason.OBSERVER_BREAK:
        path = emu.mem.read_cstr(emu.regs.ds, emu.regs.dx, encoding="cp932")
        print(f"INT 21h/3Dh @ {emu.regs.cs:04X}:{emu.regs.ip:04X} -> {path}")
        for line in emu.disassemble(emu.regs.cs, emu.regs.ip, count=5):
            print(f"  {line.cs:04X}:{line.ip:04X}  {line.text}")
```

### 5. GUI CLI オプション

```text
qutebee-debug [OPTIONS]
  -c, --config <PATH>                config.toml のパス
  -a, --autostart                    ランチャーをスキップして即座に起動
  --control-socket <PATH>            Unix ドメインソケットで IPC 待機（macOS/Linux）
  --control-port <PORT>              127.0.0.1:<PORT> で IPC 待機（0 で空きポート自動割当）
  --control-token <TOKEN>            IPC 認証トークン（--control-port 省略時は自動生成）
  --paused                           フレーム 0 で一時停止した状態で起動
  --disk-readonly                    FDD/HDD を非破壊 CoW モードで強制マウント
  --deterministic-rtc <DATETIME>     RTC 開始時刻を固定（YYYY-MM-DDTHH:MM:SS）
  --skip-sf2                         MIDI SoundFont (.sf2) の読み込みをスキップ
  --disable-audio-synth              Sound86 / MPU-PC98II の音声合成を無効化
  --archive-capacity <N>             FrameArchive リングバッファ容量（既定: 0）
  -h, --help                         ヘルプ表示
```

### 6. GDB RSP / MCP サーバの起動

```bash
# GDB RSP サーバ（Headless / GUI / 既存 GUI へアタッチ）
PYTHONPATH=python python3 -m qutebee_debug.gdb_rsp config.toml --port 1234
PYTHONPATH=python python3 -m qutebee_debug.gdb_rsp config.toml --gui --port 1234
PYTHONPATH=python python3 -m qutebee_debug.gdb_rsp --attach tcp://127.0.0.1:54321 --token <TOKEN> --port 1234

# GDB クライアント側
# (gdb) set architecture i8086
# (gdb) target remote 127.0.0.1:1234

# MCP サーバ（stdio JSON-RPC 2.0）
PYTHONPATH=python python3 -m qutebee_debug.mcp_server
```

## NEC MS-DOS イメージへのパッチ適用（`tools/qb_dospatch.py`）

同梱のクリーンルーム `qb-bios/qb_bios.rom` は NEC の著作権文字列を意図的に含まないため、純正 NEC MS-DOS（`3.10–3.30C`、`3.30D`、`5.00A`、`5.00A-H`）は起動時の `IO.SYS` 機種判定チェックで停止します。`tools/qb_dospatch.py` を使うと、元のフロッピー／HDD イメージを変更せずに**非破壊のパッチ済みコピー**を作成できます（元イメージは一切書き換えられません）。

```bash
# 何も変更せずに IO.SYS の状態を確認
python3 tools/qb_dospatch.py --check path/to/dos.img

# パッチ済みコピーを作成（元イメージは無変更のまま保持）
python3 tools/qb_dospatch.py path/to/dos.img -o path/to/dos_patched.img
```

- **対応コンテナ形式**: ベタイメージ `.img`（FDD/HDD）、Anex86 `.fdi` / `.hdi`、T98-Next `.nhd`、T98 `.thd`、Virtual98 `.vhd`。
- **主なオプション**: `--partition N` で複数パーティション HDD の対象 FAT ボリュームを選択、`--force` で既存の `--output` ファイルを上書き（入力ファイル自身への上書きは拒否されます）。

## サンプルスクリプト（`python/examples/`）

| スクリプト | 内容 |
|---|---|
| `01_boot_and_capture.py` | MS-DOS 自動起動・コマンド実行・PNG / UTF-8 テキスト / WAV 録音 |
| `02_int21_tracer.py` | `INT 21h` / `INT 18h` トレーサ（CP932 引数デコード・JSONL 出力） |
| `03_memory_watch_reverse.py` | メモリ / VRAM 書き込み元の逆アセンブル特定（`--auto-mouse` 対応） |
| `04_gui_handoff.py` | 自動操作・マウスクリック・BP 設定後に GUI FreeRun へハンドオフ＆簡易 REPL |
| `05_mimpi_batch_record.py` | `mimpi.img` を FDD2 へホットスワップし、`play` / `play5` / `play8.bat` を自動 WAV 録音 |
| `06_mouse_figure8_plot.py` | `mouse_test.img` の `MDEMO.EXE` でマウス座標 RAM を自動発見し 8 の字を描画（[デモ動画](https://youtu.be/0P2OB_qKBds)） |

実行例:

```bash
# 06: バスマウス 8 の字プロット（GUI ライブ実行）
PYTHONPATH=python python3 python/examples/06_mouse_figure8_plot.py config.toml

# 06: ヘッドレス実行＋スクリーンショット保存
PYTHONPATH=python python3 python/examples/06_mouse_figure8_plot.py config.toml --headless --save-screenshot figure8.png
```

## テストの実行

Rust ビルド・`cargo test --workspace`・`cbindgen` ヘッダ整合性チェック・Python 回帰テストを一括実行できます。

```bash
python3 scripts/run_ci_tests.py
# または
./scripts/run_ci_tests.sh
```

## ライセンスとサードパーティ表記

- **QuteBee-Debug 本体**（Rust クレートおよび Python パッケージ）は **GNU General Public License v2.0 or later (`GPL-2.0-or-later`)** の下で配布されます。全文は [LICENSE](LICENSE)、クレート・参照元および同梱 `qb-bios/qb_font.rom` に含まれるフリーフォント（東雲フォント・美咲フォント）の帰属一覧は [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) を参照してください。
- **サンプル用ディスクイメージ内のサードパーティ DOS ソフトウェア**（`python/examples/mouse_test.img` および `python/examples/mimpi.img`）は QuteBee-Debug 本体の `GPL-2.0-or-later` の適用対象外であり、各著作者の著作権および配布条件（無償・非商用頒布限定など）に従います。
  - **LSI C-86 Ver 3.30 試食版**（エル・エス・アイ ジャパン（株）、[Vector](https://www.vector.co.jp/soft/maker/lsi/se001169.html)）— `mouse_test.img` 内サンプルプログラム（`MDEMO.EXE`, `GTEST.EXE`）のビルドに使用
  - **共同製作 Graphic Library**（Misick 氏, Priss 氏, 謎の二面相 氏, けむ(Kem) 氏、[Vector](https://www.vector.co.jp/soft/dos/prog/se008423.html)）— `mouse_test.img` 内のライブラリおよびサンプルプログラムに使用・格納
  - **MIMPI**（［斎　藤］氏、[Vector](https://www.vector.co.jp/soft/dos/art/se003886.html)）— `mimpi.img` に格納

詳細は [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) の「Third-Party DOS Software in Example Disk Images」セクションを確認してください。
