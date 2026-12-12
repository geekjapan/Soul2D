[English](../en/03-standalone-model.md) | 日本語

# Soul2D だけでモデルを作って動かす

レイヤー付き PSD から作業を始め、INX 形式で保存します。
この例では 8 個のパーツからなるオリジナルキャラクターを作り、顔を左右に向け、
髪を揺らしてループ GIF に書き出します。ローカルの編集機能を使うため、
Cubism のインストール、外部サービス、画像のアップロードは不要です。

## 完成したプロジェクトを試す

リポジトリのルートでエディタをビルドします。出力先には新しいディレクトリを指定してください。

```sh
./tools/build-rust-core.sh --locked --features gui
python3 tools/verify-model-workflow.py --output out/model-demo
./out/rust/debug/soul2d-editor
```

**File > Open** から `out/model-demo/model.inx` を開き、アニメーション **Turn** を選びます。
フレーム 0 で横を向き、6 で正面を通って 12 で反対側を向き、24 で最初の姿勢に戻ります。
同じフォルダの `turn.gif` と見比べてください。
この例では、元の PSD を `detached.psd` に移動してから別のプロセスで INX を開き直しています。
この INX は単体で移動できます。

## 自分のレイヤーから始める

1. 別々に動かす部分をパーツに分け、左右の目には異なる名前を付けます。元の PSD は手元に残します。
2. **File > Import > Import PSD...** から取り込み、重なり順と透明部分を確認します。
   幅 1 ピクセルの細いパーツも表示されます。[モデル構成](01-model-structuring.md)も参考にしてください。
3. 曲げたい場所にメッシュの頂点を追加します。顔と前髪の親にそれぞれグリッドデフォーマを置きます。
   ルートノードの Inspector から標準パラメータを追加し、
   [パラメータ定義](02-parameter-definition.md)で値の範囲を確認します。
4. 顔のデフォーマには左・中央・右の姿勢、髪には両端と静止時の姿勢を設定します。
   各パラメータを単独で動かしてから、組み合わせたときの見た目を確認します。
5. 新しい名前で `.inx` に保存します。開き直してキーを編集し、Undo を試してからアニメーションを付けます。
   書き出し前に、髪がどちらに揺れても収まるカメラを追加します。

## MCP で同じ例を再現する

[サンプルスクリプト](../../../tools/verify-model-workflow.py)は専用のローカル HTTP ホストを起動し、
付属の `njc` を使用します。数値はこの例のものです。実際の作業では返された ID とモデルの大きさを使います。

| 手順 | 使用するツールと確認項目 |
|---|---|
| 取り込み | `import_psd` で `keepStructure` を有効にし、静止時の描画をレイヤーの合成結果と比較します。 |
| リグ付け | 顔・胴体・前髪に `automesh_generate` を使います。確認済みの役割名とパーツ ID の対応を `deformer_generate_humanoid` に渡し、各グリッドの子と未生成の役割を確認します。 |
| キー設定 | `parameter_create_standard` の後、顔のグリッドに `ParamAngleX` で `deformer_generate_face_turn`、前髪に `ParamHairFront` で `deformer_generate_sway` を使います。キーの置換は新規グリッドだけに行います。 |
| 動き | `animation_create`、`animation_set`、`animation_key_set` で 24 fps、25 フレームに設定します。フレーム 0・12・24 の顔の値は −30・30・−30、髪は 1・−1・1 です。 |
| 書き出し | `node_create` でカメラを追加し、`node_property_set` で表示範囲を設定します。`save`、`open`、`animation_seek` の後に 4 フレームの `render` を照合し、`export_gif` で書き出します。 |

## 個別の PNG から組み立てる

`python3 tools/verify-model-objects.py --output out/object-demo` を実行し、
`objects.inx` を開きます。この例は空のプロジェクトから始めます。
3 枚の PNG をグループ化し、マスクでリボンを切り抜き、オフスクリーン描画で
グループ全体の不透明度を調整します。`inside.png` と `outside.png` を見比べると、
マスク反転時に見える範囲の違いが分かります。**Angle** を動かすとリボンが回転します。
リボンの角の 1 つは青いパーツにウェルドで接続しています。3 枚のテクスチャは INX に保存されます。

セッションを共有する場合、対応する MCP ツールの `expectedRevision` に現在の
`revision` を渡します。競合した場合は、読み取り後にモデルが変更されています。
対象のパーツを読み直してから再試行してください。

## 既存のランタイムモデルから始める

**File > Import > Import Live2D model...** で、編集権限のある `.model3.json` を選びます。
参照先の `.moc3` と PNG は同じディレクトリ内かその配下に置いてください。
両端の姿勢を確認して、新しい INX に保存します。変形は編集できるキーに変換されます。
元のコントローラー階層、物理演算、外部モーションは取り込み対象外です。
[変換レポート](../../../doc/format-conversion-map.md)も参照してください。
取り込んだパーツやオフスクリーングループの合成設定は、Inspector で元の色とアルファのモードを確認できます。
アルファを個別に設定するには `MULTIPLY_R2` または `ADD_R2` を選びます。
従来の `MULTIPLY` や `ADD` を選ぶ前に、アルファを `OVER` に戻してください。
