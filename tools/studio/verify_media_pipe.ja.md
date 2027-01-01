# Linux Studio のメディア検査

[English](verify_media_pipe.md)

Linux の `verify_media.py --embedded --both` は、自ら起動した Chromium を CDP pipe で検査する。ほかのモードは既存の Playwright 経路を使う。起動引数の生成に Playwright 1.66.0 の Chromium 内部 API を利用する。Playwright 更新時には軽量単体と Chromium スモークを実行する。スモークは2ページ、2 Worker、Chromium の強制終了、Network・Fetch・Debugger の購読が行われないことを確認する。

検査とサンプラーは `nohup` などから引き継いだ SIGHUP の無視設定を保持する。それ以外の SIGHUP と SIGTERM では検査を中断し、回収処理を始める。

```sh
python3 -I -m unittest discover -s tools/studio -p 'test_verify_media_*py'
python3 -m playwright install chromium --only-shell
python3 -I tools/studio/verify_media_pipe_smoke.py
python3 -I tools/studio/verify_media_pipe_smoke.py --executable /absolute/path/to/chrome
```

## 1時間のメモリ検査

Python 3.10 以降と、`smaps_rollup` で `Pss` と `Pss_Anon` を提供する Linux を使う。Chromium には短い専用 TMPDIR を用意する。`BIN` はローカル Studio 実行物、`MODEL` は試験に利用できるモデル、`OUTPUT_ROOT` は既存の非公開ディレクトリを指定する。`INPUTS` は `portrait.jpg`、`pose.jpg`、`right_hands.jpg` があるディレクトリ、`ASSETS` は対応する Studio の画像認識用資材を指定する。共有テストロックを使用する環境では、サンプラー起動前に取得する。

候補版の2条件は 512/30 と 384/60 で、身体追跡を有効にして各72マーカーを設定する。JSON とメディアの出力には新規パスを使う。

```sh
umask 077
measure() {
  revision=$1
  verifier=$2
  size=$3
  fps=$4
  python3 -I tools/studio/verify_media_pss.py --output "$OUTPUT_ROOT/pss-$revision-$size-$fps.json" -- \
    python3 -I "$verifier" --embedded --both --body \
    --inputs "$INPUTS" --assets "$ASSETS" --bin "$BIN" \
    --height 1080 --size "$size" --fps "$fps" --workers 4 --seconds 3600 --markers 72 \
    --output "$OUTPUT_ROOT/media-$revision-$size-$fps" "$MODEL"
}
measure candidate tools/studio/verify_media.py 512 30
measure candidate tools/studio/verify_media.py 384 60
```

旧 Playwright 監視経路との比較では、`BASELINE` に新規のチェックアウト先を指定する。候補のチェックアウトからサンプラーを起動し、旧版の検査スクリプトを指定する。製品実行物、Playwright と対応する Chromium、モデル、資材、入力を揃える。4試行は同じテストロックで直列に実施する。

```sh
git worktree add --detach "$BASELINE" 23e7beb9
measure baseline "$BASELINE/tools/studio/verify_media.py" 512 30
measure baseline "$BASELINE/tools/studio/verify_media.py" 384 60
```

サンプラーはコマンドを1回起動し、その Linux プロセスツリーをたどる。プロセスの識別情報と Chromium の比例配分メモリ量（PSS）、匿名 PSS のみを読み取り、それぞれを Chromium 全体で合計する。起動を基準に毎分1回採取し、MiB の数値と判定を JSON に出力する。子の標準出力と標準エラーは破棄する。verify_media の標準出力を使う別のサンプラーと併用する際は、その別サンプラーと子コマンド全体をこのコマンドの内側で実行し、従来のファイル出力を利用する。

暫定基準は **両指標**に適用する。1〜5分を除外し、6〜60分の連続5分窓ごとの中央値を求める。それ以前の窓までの最小値から、後続の窓中央値への最大上昇が **128 MiB 以下**であること。31〜60分の実経過時間を分単位で使った最小二乗直線の傾きが **1 MiB/分以下**であること。いずれも観測した Chromium 全体の合計で判定する。

先頭5分の数値も確認用に残す。旧 Playwright 監視の初期化時に一度だけメモリが増えると、その後の傾きが小さくても開始水準は高くなる。起動時の段差、ウォームアップ後の最大上昇、31〜60分の傾きを別々に比較する。旧版が暫定基準を超えた場合も比較対照に使える。

終了値は合格0、子コマンド失敗または基準超過1、証拠不足2。採取の欠測・遅延・短縮、対象プロセス消失・PID 再利用・観測対象の入替があれば合格にしない。毎分の観測で PID と起動時刻を照合する。観測間に起動と終了の両方が完結した一時プロセスの挙動は判定の対象外となる。

## RTMP の強制切断

通常の同時録画・配信検査は再接続0回を要求する。再接続の確認は同じテストロックの下で `verify_live.py` を別に実行する。ローカル RTMP の受信を中断し、再接続の前後のストリームを確認する。`RECONNECT_OUTPUT` に新規出力先を指定する。

```sh
python3 -I tools/studio/verify_live.py --embedded --bin "$BIN" \
  --height 1080 --size 384 --workers 4 --inputs "$INPUTS" --assets "$ASSETS" \
  --output "$RECONNECT_OUTPUT" "$MODEL"
```
