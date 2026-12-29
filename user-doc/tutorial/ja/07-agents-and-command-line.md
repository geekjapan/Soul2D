[English](../en/07-agents-and-command-line.md)

# エージェントとコマンドラインで作業する

AI エージェント、スクリプト、端末のどれからでも、Soul2D のすべてのツールを使えます。モデルを作ってリギングする、
アニメーションを付ける、書き出す、ライブで演じる、といった作業です。このページでは接続の方法を説明します。
コマンドはリリース版のビルドを使います。リポジトリのルートで実行してください。

```sh
./tools/build-rust-core.sh --locked --release --features gui
```

## エージェントにエディターを使わせる

変更はすべてウィンドウに表示され、**Undo** で元に戻せます。

多くのエージェントは、短い設定ファイルを読んでツールを起動します。`mcpServers` を読むエージェントには、エディターの
絶対パスを指定します。

```json
{
  "mcpServers": {
    "soul2d": { "command": "/path/to/out/rust/release/soul2d-editor", "args": ["--mcp"] }
  }
}
```

この場合、エージェントが自分でエディターを開きます。すでに開いているエディターにつなぐには、ポートを指定してエディターを
起動します。エージェントは `njc` を通して接続します。

```sh
./out/rust/release/soul2d-editor --mcp-port 0 model.inx
```

```json
{
  "mcpServers": {
    "soul2d": { "command": "/path/to/out/rust/release/njc", "args": ["--kind", "editor", "bridge"] }
  }
}
```

`0` を指定すると空いているポートを選びます。エディターは自分のパソコンからの接続だけを受け付け、トークンを求めます。
トークンは `njc` が自動で見つけます。**Settings** の **MCP server (this editor)** から接続を有効にすることもできます。

エージェントだけで作業する場合、ウィンドウは不要です。同じ書き方で `soul2d-core` に `["--mcp"]` を指定してください。

## 作業中の動き

- エージェントとあなたは一つのドキュメントを共有します。あなたが何かを変えると、古い状態に基づくエージェントの次の編集は
  拒否され、エージェントは状態を読み直します。
- 大きな変更も、取り消しは 1 回で済みます。
- 保存していない作業は失われません。別のファイルを開く操作や終了は、保存するか、変更を捨てるようエージェントに伝えるまで
  拒否されます。
- パネルに入力中の内容は下書きです。適用するか破棄するまで、保存はできません。
- **Save** や **Discard** などエディターからの質問には、エージェントが答えられます。どちらにするかを伝えてください。
- あなただけが決めるものもあります。MCP サーバーのアドレス、内蔵エージェントのプログラム、ストリームキー、
  VTuber Studio の許可です。
- 保存していない作業のコピーが残ります。異常終了のあと、エディターは復元を提案します。`soul2d-core` では `recovery_list` で
  一覧を表示します。

エージェントには[操作の手引き](../../../.cursor/skills/operate-soul2d/SKILL.md)（英語）を渡してください。調べる、操作する、
確認する、という手順と、ツールの種類ごとの表があります。MCP では `resource://soul2d/skill/operate-soul2d` として読めます。

## 端末から使う

`njc` はツールを一つ実行し、結果を表示します。`key=text` は文字列を、`key:=value` は数値、true、false、リストを送ります。

```sh
./out/rust/release/njc start core -- --project "$PWD/model.inx"
./out/rust/release/njc call nodes_list
./out/rust/release/njc call node_rename id:=2 name=Head
./out/rust/release/njc call save path="$PWD/model.inx"
./out/rust/release/njc stop
```

ツールは普通の英単語で探せます。

```sh
./out/rust/release/njc --project model.inx tools search rename node
./out/rust/release/njc --project model.inx tools describe node_rename
```

一つの作業だけなら、ホストを起動する必要はありません。

```sh
./out/rust/release/soul2d-core validate model.inx
./out/rust/release/soul2d-core convert model.inx model.inp
./out/rust/release/soul2d-core render model.inx face.png --width 800 --height 800
./out/rust/release/soul2d-core export model.inx clip.mp4
```

`convert` は INX、INP、[Iki v1](08-iki.md)、PSD、KRA、`.model3.json`、CMO3、CAN3、画像のフォルダーを読み込みます。既存の出力ファイルは、
`--overwrite` を付けない限り上書きしません。動画の書き出しには FFmpeg が必要です。すべてのオプションは
[Commands](../../../doc/commands.md)（英語）にあります。

## HTTP から使う

どのプログラムからでも、`POST` で同じツールを呼び出せます。方法と例は [HTTP API](../../../doc/http-api.md)（英語）にあります。

## 次に読むもの

- VTuber スタジオで[エージェントに演じさせる](06-vtuber-studio.md#エージェントに演じさせる)。
- [1 枚の PNG から編集できるポートレートを作る](portrait.md)。手作業でも `portrait_generate` でも作れます。
