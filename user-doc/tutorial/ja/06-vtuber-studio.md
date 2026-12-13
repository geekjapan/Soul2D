[English](../en/06-vtuber-studio.md)

# VTuber スタジオでモデルを動かす

## 最初の再生

デスクトップ版 Chromium 系ブラウザー、Python 3.10 以降、同じフォルダーに置いたリリース版の
エディターとコアを使用します。PATH から `python3`（Windows では `python.exe`）を起動できるようにしてください。
INX または INP を保存し、エディターのツールバーで **VTuber Studio** を押します。
保存済みのモデルを別プロセスで開きます。**Stop Studio** で終了します。
リポジトリのルートからも起動できます。

```sh
./out/rust/release/soul2d-editor --studio model.inx
```

起動直後は合成した動きでモデルが動きます。全身モデルで顔を大きく映すときは、
**Zoom** を 2.7、**Vertical** を −0.5 にして調整してください。
既存のクリップを再生するには **Animation**、待機状態には **Idle** を選びます。
表情キーを押すとクリップ再生を終了します。パラメーター名が異なる場合は **Parameter mapping** で
各入力に別々の軸を割り当ててください。変形を設定していない軸では絵が動きません。
**Save profile** で割り当て、基準姿勢、動きの設定をダウンロードできます。**Load profile** は
モデルのパスとパラメーター構成を照合します。設定の読込時にカメラやマイクは起動しません。

## カメラとマイク

マイク入力だけなら追加のファイルは不要です。カメラ認識には MediaPipe Tasks Vision と 3 種類の
モデルをローカルで使います。初回に次のコマンドで取得してください。検証済みの取得ツールから
入手したファイルを使用します。エディターのボタンから使う場合は、起動前に環境変数
`SOUL2D_STUDIO_ASSETS` に取得先の絶対パスを設定します。

```sh
python3 -I tools/studio/fetch.py out/tracking
./out/rust/release/soul2d-editor --studio --assets out/tracking model.inx
```

**Camera**、必要に応じて **Shoulders & hands**、**Microphone** を選び、**Start devices** を押して
ブラウザーで許可します。正面を向いて **Set neutral** を押します。動きが細かく震える場合は
**Filter** を上げ、遅れが気になる場合は下げてください。**Lead** で少し先の動きを予測します。
マイク使用時は音量で口の開きを制御します。音素認識は行いません。実際のまばたきだけを反映するには
**Auto blink** をオフにします。**Hair spring** は頭の動きに応じた独自のバネ計算で、
Cubism の物理設定は読み込みません。顔を見失うと待機姿勢に戻ります。**Stop** でデバイスを解放します。
**Away** は離席画面に切り替わりますが、デバイスは動作を続けます。入力映像とマイク音声は
ローカルのブラウザー内で処理します。

## 配信出力

**Open output** でモデルだけの画面を開けます。**Copy OBS URL** で閲覧専用 URL をコピーし、
OBS のブラウザソースに 960 × 540 で設定します。操作ページは起動したままにしてください。
背景は透過、緑、青、暗色から選べます。操作 URL には操作権限があります。
どちらの URL も公開せず、再起動時に OBS の設定を更新してください。
**Record WebM** は対応ブラウザーで音声なしの映像を保存し、約 128 MiB で自動停止します。
fps は目標値です。遅い場合は描画サイズを下げます。バックグラウンドのタブは更新頻度が下がる場合があります。

仮想カメラには起動時の Python 環境に NumPy と pyvirtualcam、OS 側に v4l2loopback や
OBS Virtual Camera などの対応バックエンドが必要です。次のようにホストを直接起動し、単色背景を
選びます。960 × 540 の RGB 映像を出力し、最新フレームを 30 fps で繰り返します。

```sh
python3 -I tools/studio/host.py --core out/rust/release/soul2d-core --virtual-camera model.inx
```

## 外部操作と 2 人の同時表示

```sh
./out/rust/release/soul2d-editor --studio --osc-port 39540 first.inx second.inx
```

**Performer** で対象を選び、入力を切り替えます。ローカル UDP 入力は **External tracker** を使います。
OSC、VMC、任意の iPhone ブリッジは[通信仕様](../../../doc/vtuber-studio-spec.md)を参照してください。
ローカルの受信口には認証がなく、同じ PC の別アプリからも操作できます。使わない場合はポート指定を省きます。
2 人目は別の入力やクリップを使用できます。カメラとゲームパッドは共通です。**Gamepad** は
ブラウザーが検出した最初のコントローラーを使います。左スティックで顔の向き、右で傾きと視線、
左右のショルダーボタンでまぶた、右トリガーで口を動かします。

操作ページにフォーカスを置き、入力欄から外れているときに **1～5** で標準、笑顔、驚き、悲しみ、
ウインクを選べます。**6～8** はハート、紙吹雪、離席です。Stream Deck ではキーボード入力か
ローカルイベントを割り当てます。**Quit** でセッションを終了します。
ブラウザーのタブを閉じただけではホストは終了しません。
