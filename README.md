# Rust Paint (2026_11_10_Rust_GUI_on_windows)

Windows 10 / 11 (64bit) 向けのお絵描きソフトです。Rust + [egui / eframe](https://github.com/emilk/egui) で作られた単体実行できる exe です。

## 主な機能

- 下絵: PNG / JPEG / BMP を読み込み、編集禁止のレイヤーとしてキャンバス背景に表示
- 描画: ペン (自由線・クリックで点・Shift で直線)、直線ツール (始点→終点)、線幅 1 / 2 / 4 / 8 / 16 / 32 px、RGB 指定 + カラーパレット
- テキスト: キャンバスをクリックして入力 (日本語 IME 対応、英語・日本語・中国語・韓国語・欧文)、文字サイズは数値入力 (8〜400 px)、インストール済みフォントから選択
- 消しゴム: ドラッグで消去 (サイズ指定)、矩形選択 + Delete で範囲消去
- レイヤー: 下絵 (編集禁止) + 描画 (編集可)。表示の切替
- Undo / Redo: それぞれ 100 回
- 保存: 独自形式 `.paint` (レイヤー・描画内容・色・線幅・キャンバスサイズ)、PNG / 透過 PNG 書き出し
- ズーム (10%〜3200%、Ctrl+マウスホイール) とスクロール

操作方法は [docs/UserManual.md](docs/UserManual.md) を参照してください。

## ダウンロード

ビルド済みの実行ファイルは [Releases](https://github.com/JetContrail/2026_11_10_Rust_GUI_on_windows/releases) からダウンロードできます。`paint-vX.Y.Z-windows-x64.zip` を展開し、`paint.exe` を実行してください (インストール不要、Windows 10 / 11 64bit)。コード署名をしていないため、初回起動時に SmartScreen の警告が出た場合は「詳細情報」→「実行」を選んでください。

リリース手順 (開発者向け): `Cargo.toml` の `version` を更新した PR をマージし、`git tag vX.Y.Z && git push origin vX.Y.Z` を実行すると、`.github/workflows/release.yml` がテスト・スモークテスト後に Releases へ公開します。

## ビルド方法

必要なもの (Visual Studio は不要です):
- [Rust](https://rustup.rs/) stable (1.95 以上) の GNU ツールチェーン (`stable-x86_64-pc-windows-gnu`)。リンクは Rust 同梱の GNU リンカーで行います
- GNU 版の MinGW-w64。推奨は [MinGW-Builds](https://github.com/niXman/mingw-builds-binaries/releases) の `x86_64-<版>-release-posix-seh-msvcrt-<版>.7z` です (CI は 16.2.0-rt_v14-rev1 を使用)。展開した `mingw64\bin` を PATH に追加してください

GNU 版 MinGW-w64 が必要なのは、依存クレート (windows-link など) のために rustc がビルド中に `dlltool` で Windows API の取り込みライブラリを作り、GNU の `dlltool` が同じフォルダーの GNU アセンブラー (`as.exe`) を呼ぶためです。rustup の GNU ツールチェーンには `as.exe` が含まれません。llvm-mingw は GNU 版の代わりになりません ([#38](https://github.com/JetContrail/2026_11_10_Rust_GUI_on_windows/issues/38))。

```powershell
rustup self update                              # rustup を最新にする
rustup default stable-x86_64-pc-windows-gnu     # GNU ツールチェーンを既定にする (初回のみ)
./scripts/build.ps1                             # cargo build --release --locked を実行
```

`target\release\paint.exe` が生成されます。C ランタイムなどを静的リンクしているため、この exe 1 つをコピーするだけで動作します (MinGW の DLL も不要)。`rust-toolchain.toml` はツールチェーンを固定せず、`rustup default` で選んだものを使います。CI の成果物 (`paint-windows-x64`) からも取得できます。

`scripts/build.ps1` は PATH から GNU 版 MinGW-w64 の `dlltool.exe` (同じフォルダーに `as.exe` があるもの) を探し、llvm-mingw などが PATH の先にあってもそれを使ってビルドします。`./scripts/build.ps1 test --workspace` のように cargo の引数も渡せます。スクリプトの実行が無効になっている PC では `powershell -ExecutionPolicy Bypass -File scripts\build.ps1` で実行してください。

GNU 版 MinGW-w64 の bin が PATH の先頭にあれば、`cargo build --release --locked` でもビルドできます。llvm-mingw の `dlltool.exe` が先に見つかる場合、`cargo build` は起動直後に落ちる exe を作らないようビルドを止めて案内を表示します。その状態で一度ビルドした場合は、PATH を直したあと `cargo clean` してください (`scripts/build.ps1` では不要です)。

## 実行方法

```powershell
cargo run --release      # またはエクスプローラーで target\release\paint.exe をダブルクリック
```

## 画面説明

![メイン画面](docs/images/main-window.png)

| 場所 | 内容 |
|---|---|
| 上 | メニュー (ファイル / 編集 / 表示) |
| 左 | ツールパレット: ツール (ペン / 直線 / 消しゴム / 範囲選択 / テキスト)、線幅、文字サイズ・フォント (テキスト選択時)、消しゴムサイズ、色 (RGB・パレット) |
| 中央 | キャンバス (透明部分は市松模様)。はみ出す場合はスクロールバー・ホイール・中ボタンドラッグで移動 |
| 右 | レイヤーパネル: 描画 (編集中)・下絵 (編集禁止) と表示切替 |
| 下 | ステータスバー: ツール、キャンバスサイズ、倍率、カーソル座標、Undo/Redo 件数、メッセージ |

| ショートカット | 動作 |
|---|---|
| Ctrl+O | 画像 (下絵) を開く |
| Ctrl+S | 保存 (初回は保存先を選択) |
| Ctrl+Z / Ctrl+Y | 元に戻す / やり直し |
| Delete | 選択範囲を削除 |
| Esc | 選択解除 |
| Ctrl+マウスホイール | ズーム (カーソル位置が中心) |
| Shift (ドラッグ中) | 直線 |
| Shift+マウスホイール | 横スクロール |

## アーキテクチャ

MVVM 準拠で、責務ごとに crate を分けています。依存の向きはコンパイラで強制され、ファイル入出力は Domain の trait (port) 経由で注入します (依存関係逆転)。

```mermaid
graph TD
    UI["paint-ui (View + 起動処理, paint.exe)"] --> APP["paint-app (ViewModel)"]
    UI --> PERSIST["paint-persistence (画像・.paint 入出力)"]
    APP --> TOOLS["paint-tools (ツールロジック)"]
    APP --> ENGINE["paint-engine (描画エンジン)"]
    APP --> DOMAIN["paint-domain (モデル・Undo/Redo・port)"]
    TOOLS --> DOMAIN
    ENGINE --> DOMAIN
    PERSIST --> DOMAIN
```

- 描画内容はラスタではなく描画操作 (`DrawOp`) の列で保持し、Undo/Redo と将来の SVG / PDF 出力に対応します
- 新しいツール・図形・出力形式は、それぞれ `paint-tools`・`DrawOp` + `paint-engine`・`paint-persistence` への追加で拡張できます

詳細: [docs/Architecture.md](docs/Architecture.md)、ファイル形式: [docs/FileFormat.md](docs/FileFormat.md)、テスト方針: [docs/TestStrategy.md](docs/TestStrategy.md)、開発計画: [docs/DevelopmentPlan.md](docs/DevelopmentPlan.md)。API ドキュメントは `cargo doc --workspace --no-deps --open` で生成できます。

## 開発ルール

- GitHub Flow: `main` から `devin/<timestamp>-<slug>` などの作業ブランチを切り、Pull Request でマージします。`main` への直接コミットは禁止です
- Issue 駆動: すべての作業は Issue に紐づけます。仕様の不明点は推測で実装せず、Issue で PO の承認を得ます
- すべての変更にテストを追加します
- CI (GitHub Actions、windows-latest / ubuntu-latest) が以下を実行し、すべて成功しないとマージしません

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked          # Unit / Integration / E2E
cargo build --release --locked
./scripts/check-gnu-exe.ps1              # GNU リンカーでリンクされ、ランタイム DLL 不要か (Windows)
./scripts/smoke.ps1                      # 起動 3 秒以内・メモリ 500MB 以下 (Windows)
```

## ライセンス

[MIT License](LICENSE)。依存クレートはそれぞれのライセンス (MIT / Apache-2.0 など) に従います。
