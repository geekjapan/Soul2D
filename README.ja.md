# Soul2D

[English](README.md) | 日本語

> この文書は [README.md](README.md)（英語）の日本語訳です。正本は英語版です。内容が食い違う場合は英語版に従ってください。

Soul2D は、Rust 製の編集コアを持つ実験的な 2D モデルエディタです。
旧名は VSoul25D です。実行ファイルは `soul2d-core`（ヘッドレス CLI と MCP ホスト）、
`njc`（MCP クライアント）、`soul2d-editor`（実験的な GUI）の 3 つです。
C ABI のシンボル、MCP のリソース識別子、旧設定ディレクトリは互換性のため以前の名前のままです。
[nijigenerate](https://github.com/nijigenerate/nijigenerate) と
[Inochi2D](https://github.com/Inochi2D/inochi-creator) から引き継いだコードとワークフローを発展させています。

**開発状況：未完成です。バイナリ配布は停止しています。**
このリポジトリはソースの閲覧と開発のために公開しています。サポート対象のリリース、インストーラー、
Nightly ビルド、Flatpak 配布はありません。
このリポジトリは新しい Git 履歴から始まります。それ以前の開発履歴は公開していません。

## 現在の範囲

Rust の Session が、ドキュメントの状態、リビジョン、undo/redo、保存を管理します。
クライアントは JSONL CLI、stdio と HTTP の MCP、`njc` MCP クライアント、ACP エージェントパネルを備えた
実験的な Rust GUI です。以前の D アプリケーションは削除済みです。
[移行マップ](doc/rust-module-migration-map.md)に、各 D モジュールの置き換え先と残っている不足点をまとめています。

現在の作業対象は、INP/INX の編集、シーンのプレビュー、パラメータとデフォーマの操作、
CMO3/CAN3 ソースファイルの限定的な読み取りと編集です。
INX プロジェクトを使うと、Soul2D だけでモデル制作、リグ付け、ポーズ調整、アニメーション、
保存と再編集ができます。Cubism Editor や SDK のインストールは不要です。
[Live2D との準互換](doc/acceptance-scope.md)の対象はモデルの見た目と動きです。
Cubism のプロジェクトファイルとの互換性は目標に含めません。
[Soul2D だけでモデルを作って動かす](user-doc/tutorial/ja/03-standalone-model.md)では、
レイヤー付き PSD、部位ごとの PNG、既存の Live2D ランタイムモデル
（`.model3.json`、`.moc3`、テクスチャ）から始める手順を紹介します。
一枚絵の場合は、[部位の分割案を確認](user-doc/tutorial/ja/05-illustration.md)してから
リグを付けます。保存した INX は開き直して編集を続けられます。
対応状況は形式と操作ごとに異なります。ソースファイルを読み書きできても、
他のエディタで正しく描画・再生できることは保証されません。

INX クリップの **Timeline > Media tracks** で、モデルのパラメータや頂点の動きに合わせて、
画像やガイドを動かしたり、WAV の音量にキーを打ったりできます。
Soul2D で動きをプレビューし、書き出した動画で音声を確認できます。

**CAN3 source / edit anchors** では、リンクした素材から Image・Guide・Sound のトラックを作成できます。
対応する形式では Image に足りないチャンネルを追加でき、スカラーキー、ハンドル、補間方式、
位置のキーを編集できます。音量キーを使えるのは Soul2D で作成したリンク付きプロジェクトのみです。
読み込んだ既存の CAN3 の Sound トラックは固定音量を維持します。

次の作業は未完成です。

- パッケージング：`build-aux/osx/BuildUniversal.sh` は Rust バイナリから署名なしの macOS アプリバンドルを作ります
  （arm64 ホストで universal `x86_64 arm64` ビルドを実行。`x86_64` スライスは Rosetta での起動確認のみ。DMG は作成と
  マウントを確認済み）。Flatpak マニフェストと WiX プロジェクトは `.github/workflows/packaging.yml` でのみビルドされます。
  どちらのパッケージもユーザーのマシンにインストールしたことはなく、署名もしていません。[BUILD.md](BUILD.md) を参照してください。
- エディタの実操作による検証の拡充。macOS での作成・undo・保存・再読み込みと、
  Linux の仮想ディスプレイでの画像・音量キーの編集を確認しています。
- 表示情報と物理設定以外の Live2D ランタイムデータの書き出し。`live2d.cdi3.export` は `.cdi3.json` を、
  `live2d.physics3.export` は `.physics3.json` を書き出しますが、`.model3.json`、`.pose3.json`、`.exp3.json`、
  `.moc3` は書き出しません。
- ArtPath のネイティブな評価・描画、Glue の作成と編集、
  サンプルで計測できなかったデフォーマのケース。保存された ArtPath 制御点は編集できますが、
  ネイティブな描画への対応を示すものではありません（[doc/live2d-authoring.md](doc/live2d-authoring.md) を参照）。
- Windows、macOS、および Metal、CUDA、Vulkan、ROCm などの GPU バックエンドの実運用レベルの検証。

実験にはモデルのコピーを使ってください。

## ドキュメント

- [チュートリアル](user-doc/tutorial/ja/01-model-structuring.md)：モデルの構成と
  [パラメータの定義](user-doc/tutorial/ja/02-parameter-definition.md)。
- [INX のアニメーションに画像・ガイド・音声を使う](user-doc/tutorial/ja/03-animation-media.md)。
- [INX モデルに線を描き、トレース、アニメーション、マスクを使う](user-doc/tutorial/ja/04-brush-strokes.md)。
- [オフラインでイラストを分割し、部位を確認して顔と髪を動かす](user-doc/tutorial/ja/05-illustration.md)。
- [1 枚の PNG から目、唇、前髪を分離した編集可能なモデルを作る](user-doc/tutorial/ja/portrait.md)。
- [VTuber スタジオ](user-doc/tutorial/ja/06-vtuber-studio.md)で保存済みモデルを動かし、OBS に出力する。
- [エージェントとコマンドラインで作業する](user-doc/tutorial/ja/07-agents-and-command-line.md)。
- [Iki v1 モデルを編集し、ポーズを確認して Iki に書き出す](user-doc/tutorial/ja/08-iki.md)。
- [コマンドブラウザー](user-doc/command-browser.ja.md)：エディタ内から操作とツールを実行します。
- [CMO3 と CAN3 の処理上限](doc/authoring-capacity.md)（英語）に、検証済みの編集操作とファイルの制限をまとめています。
  描画用の作業メモリが 640 MiB の上限を超えた場合は、出力画像の幅と高さを小さくして再度お試しください。
- [ソースからのビルド](BUILD.md)と[エディタの翻訳](TRANSLATING.md)（英語）。
- [開発者向けドキュメントの索引](doc/README.md)（英語）：[アーキテクチャ](doc/ARCHITECTURE.md)、
  [MCP API](doc/mcp_api.md)、[形式変換マップ](doc/format-conversion-map.md)。

ドキュメントの正本は英語です。ユーザー向けのページには日本語版があり、英語版と相互にリンクしています。

## ソースからのビルド

前提条件とビルドコマンドは [BUILD.md](BUILD.md) を参照してください。

Rust と Cargo をインストールしたあと、Rust コアと CLI を次のようにビルドします。

```sh
cargo fetch --locked --manifest-path rust/Cargo.toml
./tools/build-rust-core.sh --locked
printf '%s\n' '{"op":"new"}' | ./out/rust/debug/soul2d-core
```

CLI は JSON で応答します。stdio MCP を使うには次を実行します。

```sh
./out/rust/debug/soul2d-core --mcp
```

実験的な Rust GUI は次のとおりです。

```sh
./tools/build-rust-core.sh --locked --features gui
./out/rust/debug/soul2d-editor
```

GUI にはグラフィカルなデスクトップ環境と OpenGL が必要です。

## エージェント、端末、HTTP から使う

AI エージェントやスクリプトから、Soul2D のすべてのツールを使い、アバターをライブで演じさせることができます。開いているエディタも
操作できます。`./out/rust/debug/soul2d-editor --mcp-port 0` は空いているポートで MCP と HTTP を提供し、`--mcp` は標準入出力で
MCP を提供します。エディタを開いていないときは、`soul2d-editor --settings` に `list`、`get KEY`、`set KEY VALUE` を付けて設定を
読み書きできます。

- はじめに[エージェントとコマンドラインで作業する](user-doc/tutorial/ja/07-agents-and-command-line.md)を読んでください。
- VTuber スタジオで[エージェントに演じさせる](user-doc/tutorial/ja/06-vtuber-studio.md#エージェントに演じさせる)。
- リファレンス（英語）：[コマンド](doc/commands.md)、[HTTP API](doc/http-api.md)、[Studio のツール](doc/studio-api.md)。

## 継続的インテグレーション

CI は `main` 宛てのプルリクエスト、`main` への push、手動実行で動きます。

- [Rust CI](.github/workflows/rust-core.yml) は Linux、Windows、macOS でコア、CLI、GUI をビルドしてテストします。
  Linux ではヘッドレスの X11 と Wayland でエディタを起動し、FFmpeg でメディア出力も検証します。
- [Packaging](.github/workflows/packaging.yml) は、パッケージの元になるファイルが変わったときに
  Flatpak バンドルと Windows MSI をビルドし、簡単な動作確認をします。

署名と公開はリリース時に行います。お手元のファイルへの対応を判断する際は、
[検証範囲](doc/acceptance-scope.md)に記載のテストデータと制限をご覧ください。

## 貢献と不具合報告

Soul2D の問題は[このリポジトリの Issue トラッカー](https://github.com/geekjapan/Soul2D/issues)に報告してください。
コミットハッシュ、プラットフォーム、ビルドコマンド、再現手順を含めてください。
ログやスクリーンショットから認証情報、個人のパス、モデルデータを取り除いてください。
再配布の許可がない第三者のモデルは添付しないでください。

変更は目的を絞り、形式を編集するときは未知のソースデータを保持し、変更した動作を確認してください。
手動の確認手順と任意の自動テストは [BUILD.md](BUILD.md) に記載しています。

## ライセンスと謝辞

プロジェクトのコードは [BSD-2-Clause](LICENSE) でライセンスされています。
元の Inochi2D と nijigenerate の著作権表示と[貢献者のクレジット](CONTRIBUTORS.md)を保持しています。

プロジェクトのアートワークは自作で、`tools/generate-project-artwork.py` で生成しています
（[res/ARTWORK.md](res/ARTWORK.md) を参照）。引き継いだアートワークは BSD-2-Clause のプロジェクト条件の下で
置き換えました。同梱のフォント、取り込んだコード、外部の依存関係には、それぞれの表示と条件があります。
[THIRD_PARTY.md](THIRD_PARTY.md) を参照してください。
BSD ライセンスは、第三者のモデル、ブランド、商標に対する権利を付与しません。Live2D と Cubism の名称は
形式と互換性の対象を示すためのものです。Soul2D は独立したプロジェクトであり、Live2D Inc. とは関係ありません。

現在の第三者ライセンス表示と公開上の制約は [THIRD_PARTY.md](THIRD_PARTY.md) を参照してください。
