# `.paint` プロジェクトファイル形式 (version 3)

関連 Issue: #3, #8, #40, #42

- UTF-8 の JSON。人が読めて差分確認しやすく、`version` により将来の拡張と後方互換を保つ
- 下絵画像は PNG にエンコードし Base64 で埋め込む (単一ファイルで完結。#1 Q5 の承認内容に従う)

```json
{
  "format": "rust-paint-project",
  "version": 3,
  "canvas": { "width": 1280, "height": 720 },
  "layers": [
    {
      "id": 0, "name": "下絵", "visible": true, "locked": true,
      "content": { "type": "raster", "png_base64": "iVBORw0KGgo..." }
    },
    {
      "id": 1, "name": "描画", "visible": true, "locked": false,
      "content": {
        "type": "vector",
        "base_png_base64": "iVBORw0KGgo...",
        "ops": [
          { "type": "stroke", "color": [255, 0, 0, 255], "width": 4, "points": [[10.5, 20.0], [30.0, 40.0]] },
          { "type": "erase", "width": 16, "points": [[12.0, 22.0]] },
          { "type": "clear_rect", "x": 0, "y": 0, "width": 100, "height": 50 },
          { "type": "text", "text": "こんにちは\nHello", "origin": [40.0, 60.0], "size": 32, "color": [0, 0, 0, 255], "font": "Yu Gothic UI" },
          { "type": "move", "x": 0, "y": 0, "width": 100, "height": 50, "dx": 20, "dy": -5 },
          { "type": "image", "x": -10, "y": 30, "png_base64": "iVBORw0KGgo..." }
        ]
      }
    }
  ]
}
```

| フィールド | 内容 |
|---|---|
| `format` | 固定文字列。異なるファイルの誤読込を防ぐ |
| `version` | 形式バージョン。保存は常に 3。読込は 1〜3 に対応し、未知の新しい version はエラーにする |
| `canvas` | キャンバスサイズ (px) |
| `layers` | 下から順のレイヤー一覧 (レイヤー情報: id / 名前 / 表示 / 編集禁止) |
| `content.type = raster` | 下絵。`png_base64` は省略可 (下絵なし) |
| `content.type = vector` | 描画内容。`ops` は描画順 |
| `base_png_base64` | (version 3) 以前のビルド (PR #43〜) が古い操作を焼き込んだ土台画像。現在のビルドは新たに焼き込まないが、読み込んだ土台はそのまま保存する (透明度付き PNG の Base64)。`ops` の下に、キャンバスの左上に合わせて描画する。キャンバスより小さいことも、キャンバス外に隠れた絵を残すため大きいこともある (最大 4096×4096)。焼き込みがなければ省略 |
| `color` | RGBA 各 0-255 (色情報) |
| `width` | 線幅 / 消しゴムサイズ (px) |
| `text` | 文字列 (UTF-8、改行は `\n`)。空文字は不可 |
| `origin` | テキストの左上座標 (px) |
| `size` | 文字サイズ (px、8〜400) |
| `font` | フォントファミリー名。読込先の PC に無い場合や、そのフォントに無い文字は代替フォントで描画する |
| `type = move` | (version 2) 右ドラッグでの移動。`x` / `y` / `width` / `height` の範囲の画素を `(dx, dy)` px 動かし、元の範囲は透明になる。画素は持たず、読み込み時にそれまでの操作で描かれた内容を動かす (はみ出た部分は描画しない) |
| `type = image` | (version 2) 貼り付けた画像 (透明な余白は除いて保存)。`x` / `y` は左上の座標 (px、負やキャンバス外も可。はみ出た部分は描画しない)。`png_base64` は透明度付き PNG の Base64 |

読込時の検証: `format` の一致と対応 version (1〜3)、キャンバスサイズの上限、下絵サイズとキャンバスサイズの整合、座標が有限値であること。不正な場合はエラーを返し、現在のドキュメントは変更しない。

`move` が動かすのは、その時点のキャンバス内にある画素だけ。小さい下絵の読み込み後は、移動元がキャンバス外の部分は描画されない (#41 で仕様として確定)。ただし下絵の読み込みより前に土台へ焼き込まれた `move` は、移動後の画素として残る。

`clear_rect` / `move` の範囲がキャンバス外にはみ出している場合 (小さい下絵を読み込んだ後など) は、キャンバス内に切り詰めて読み込む。

## バージョン履歴

| version | 変更 | 互換性 |
|---|---|---|
| 1 | 初版 (v0.1.x) | — |
| 2 | 操作 `image` / `move` を追加 (切り取り・貼り付け・移動、#40) | version 1 のファイルはそのまま読める。version 2 のファイルは v0.1.x では開けない |
| 3 | 描画レイヤーに `base_png_base64` を追加 (古い操作の焼き込み、#42) | version 1・2 のファイルはそのまま読める。version 3 のファイルは v0.1.x では開けない |
