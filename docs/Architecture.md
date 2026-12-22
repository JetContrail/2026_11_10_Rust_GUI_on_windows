# アーキテクチャ

関連 Issue: #3

## 1. 方針

- **MVVM 準拠**: View (egui) は ViewModel の状態を描画し、ユーザー操作を ViewModel のコマンドに変換するだけ。アプリの状態・ロジックは全て GUI 非依存の crate に置き、GUI なしでテストできる
- **関心の分離**: UI / ViewModel / Tool Logic / Drawing Engine / Domain / Persistence を個別 crate に分け、依存方向をコンパイラで強制する
- **依存関係逆転 (DIP)**: ファイル入出力の抽象 (port trait) は Domain に定義し、Persistence がそれを実装する。ViewModel は trait にのみ依存し、具体実装は実行ファイル (composition root) で注入する

## 2. crate 構成と依存方向

```mermaid
graph TD
    UI["paint-ui<br/>(View + composition root, bin: paint.exe)"]
    APP["paint-app<br/>(ViewModel / Application)"]
    TOOLS["paint-tools<br/>(Tool Logic)"]
    ENGINE["paint-engine<br/>(Drawing Engine)"]
    PERSIST["paint-persistence<br/>(Persistence adapters)"]
    DOMAIN["paint-domain<br/>(Domain model + ports)"]

    UI --> APP
    UI --> PERSIST
    APP --> TOOLS
    APP --> ENGINE
    APP --> DOMAIN
    TOOLS --> DOMAIN
    ENGINE --> DOMAIN
    PERSIST --> DOMAIN
```

| crate | 責務 | 外部依存 |
|---|---|---|
| `paint-domain` | 色・座標・キャンバス・レイヤー・描画操作 (`DrawOp`)・ドキュメント・Undo/Redo 履歴・入出力 port (`ProjectStore` / `ImageImporter` / `ImageExporter`) | なし (std のみ) |
| `paint-engine` | `DrawOp` のラスタライズ (アンチエイリアス付き円形ブラシ)、消去、レイヤーキャッシュ (確定バッファ + プレビューバッファ)、レイヤー合成、テキストのレイアウトとラスタライズ (スケーラブルフォント + 代替フォント) | `ab_glyph` |
| `paint-tools` | マウス入力 (押下/移動/離す + 修飾キー) を `DrawOp` や選択範囲に変換する `Tool` trait と各ツール | なし |
| `paint-persistence` | port の実装: 画像読込 (PNG/JPEG/BMP)、`.paint` 保存/読込、PNG 書き出し、システムフォント一覧/読込 (`FontSource`) | `image`, `serde`, `serde_json`, `base64`, `fontique` |
| `paint-app` | `EditorViewModel`: ドキュメント・履歴・ツール・ビューポート (ズーム/スクロール)・選択範囲・ファイル状態を管理し、UI からのコマンドを処理 | なし (port 経由) |
| `paint-ui` | eframe/egui による画面 (ツールパレット/キャンバス/レイヤーパネル/ステータスバー)、ショートカット、ファイルダイアログ、依存注入、画面文言 (`i18n.rs` に言語別の文言表として集約。現在は日本語のみ) | `eframe`, `egui`, `rfd` |

## 3. 主要な型

```text
Document
 ├─ canvas: CanvasSize
 └─ layers: Vec<Layer>             … 将来のレイヤー無制限化に備え Vec で保持
      Layer { id, name, visible, locked, content }
        content = LayerContent::Raster(Option<RasterImage>)   … 下絵 (locked = true)
                | LayerContent::Vector { base, ops }          … 描画レイヤー (base = 焼き込んだ画像、ops = Vec<DrawOp>)

DrawOp = Stroke { color, width, points }    … ペン / 点 / 直線
       | Erase  { width, points }           … 通常消しゴム
       | ClearRect { rect }                 … 範囲消去 / 切り取り / 移動元
       | Text { text, origin, size, color, font }
       | Move { rect, dx, dy }              … 選択範囲の移動 (画素は持たない)
       | Image { x, y, image }              … 貼り付け (透明な余白は除く。はみ出た部分は描画しない)

History { undo: VecDeque<EditCommand>, redo: Vec<EditCommand>, limit }
EditCommand = AddOp { layer, op }
            | ReplaceUnderlay { before, after }
```

- 描画内容は **描画操作 (ベクタ) の列** として保持する。これにより `.paint` に色・線幅情報をそのまま保存でき、Undo は操作の取り消しだけで済み (画像スナップショット不要でメモリ効率が良い)、将来の SVG/PDF 出力にも流用できる
- 画面表示用のラスタは `paint-engine` の `LayerCache` が保持し、操作追加時は差分描画、Undo/Redo 時は再構築する

## 4. データフロー (描画 1 ストローク)

```mermaid
sequenceDiagram
    participant V as View (egui)
    participant VM as EditorViewModel
    participant T as Tool
    participant E as LayerCache
    V->>VM: pointer_down(canvas_pos, modifiers)
    VM->>T: on_press
    T-->>VM: Preview(DrawOp)
    VM->>E: set_preview(op) → dirty rect
    V->>VM: pointer_move / pointer_up
    T-->>VM: Commit(DrawOp)
    VM->>VM: history.push(AddOp) / document 更新
    VM->>E: commit(op)
    V->>V: 変更領域のみテクスチャ部分更新
```

### 切り取り・コピー・貼り付けと移動 (#40)

- 切り取り = コピー + `ClearRect`、貼り付け = `Image`、右ドラッグでの移動 = `Move`。いずれも 1 回の Undo 単位
- `Move` は範囲とずらす量だけを持ち、描画時にその時点のレイヤーの画素を切り出して動かす。移動 1 回で増えるメモリは数十バイト (画素の一時コピーは描画中だけ)
- 貼り付けは画像の透明な余白を除いて `Image` にする。同じコピーを何度貼り付けても画素は共有する (`Arc`)
- 右ドラッグは `ToolController` の `Moving` ジェスチャー (`Preview(Move)` / `Commit(Move)` イベント)
- クリップボードは `paint-ui` の `ImageClipboard` trait で抽象化し、本番は `SystemClipboard` (arboard、Windows クリップボード)、E2E テストはメモリ上の偽物を使う。ViewModel はクリップボードに依存しない
- 最後にコピーした画像を ViewModel が覚えておき、クリップボードから戻ってきた画像が同じなら元の透過情報を保持する (透明度はクリップボードで失われることがあるため、不透明な画素の色だけで比較)。貼り付け位置は、カーソルがキャンバス上にあればカーソル位置を左上、キャンバス外 (メニュー実行など) なら表示中の左上とする (#44)

### 古い操作の焼き込み (#42)

- Undo で戻せなくなった操作のデータ量がキャンバス 1 枚分 (幅×高さ×4 バイト) を超え、かつ土台画像 `base` の増加分より大きいとき、まとめて `base` に描画し、`ops` から削除する。判定は編集のたびとプロジェクトを開いたとき (`PaintViewModel::bake_old_ops`)
- 対象は `History::bakeable_ops` が決める。Undo で戻せる直近 100 回分は焼き込まないので、この範囲の画像はメモリに残る
- `base` はキャンバスの左上に合わせ、絵のある範囲まで広げる (最大 4096×4096 = 64 MiB)。小さい下絵で隠れた絵も残り、大きい下絵を開くと再び現れる
- 移動元が現在のキャンバス (または Undo で戻れるキャンバス) の外にかかる `Move` は、キャンバスの大きさで結果が変わるため、それ以降の操作も含めて焼き込まない。移動元が収まるキャンバスに戻るか、保存して開き直すと再び対象になる
- この PC に無いフォントや文字を使うテキスト以降の操作も焼き込まない。代替フォントの見た目で固定されるのを防ぎ、フォントのある PC で開けば元の見た目に戻る
- 焼き込んだ部分は線や色の情報を失う。基準以下の絵はすべてベクタのまま残る

## 5. エラー処理とクラッシュ対策

- I/O・デコード失敗は `Result` で ViewModel まで返し、ステータスバー / ダイアログで通知 (アプリは継続)
- 本番コードで `unwrap` / `expect` を使用しない (clippy `unwrap_used` / `expect_used` を `warn`、CI は `-D warnings`)
- 座標はキャンバス外でもクリップして安全に処理

## 6. 拡張ポイント (今後追加予定機能)

| 将来機能 | 拡張方法 |
|---|---|
| レイヤー無制限化 | `Document.layers` は既に `Vec`。`EditCommand` にレイヤー追加/削除/並べ替えを追加し、レイヤーパネルにボタンを追加 |
| PDF / SVG 出力 | `ImageExporter` と同様の port (`DocumentExporter`) を追加。描画内容がベクタ (`DrawOp`) なので SVG パスへ直接変換可能。焼き込んだ `base` は画像として埋め込む |
| 図形描画 | `Tool` trait を実装した新ツール + `DrawOp` に `Shape` を追加 |
| テキスト描画 | `DrawOp::Text` + テキストツール。ラスタ化は engine に追加 |
| ブラシ機能 | `Stroke` に `brush: BrushKind` を追加し、engine のスタンプ関数を差し替え |
| タブレット筆圧 | 点列を `Vec<StrokePoint { pos, pressure }>` に拡張 (ファイル形式は version で互換維持)。egui の `Touch`/pen 入力を ViewModel に渡す |
| マクロ機能 | ViewModel の公開コマンド (`EditorCommand`) が全操作を表現しているため、コマンド列の記録・再生で実現 |
| プラグイン | `Tool` / `DocumentExporter` trait をプラグイン境界とし、レジストリ (`ToolRegistry`) に登録する方式 |
