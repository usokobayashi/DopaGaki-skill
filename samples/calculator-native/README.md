# dopagaki-native

ドパガキ電卓のネイティブ作り直し（利用者決定 2026-12-09、Vault 決定 D-002）。
WebView 版モックアップの仕様（Vault「仕様/モックアップ仕様メモ」が正本）を
Rust ネイティブで実装する。狙いは実行時の軽さと構造的な軽さ：
演出オブジェクトは全てオブジェクトプールで回し、フレームごとの確保をしない。

## 構成

| クレート | 役割 |
|---|---|
| `crates/dopagaki-core` | 計算コア（UI 非依存）。モックアップ JS の10進厳密計算を 1:1 移植。依存クレートなし（BigInt も自前） |
| `crates/dopagaki-fx` | 演出・ゲーム状態。オブジェクトプール、粒・スキャッター・ブロック崩しの状態機械（描画なし）。ブロック崩しはマルチボール＋定番3種アイテム対応済み |
| `crates/dopagaki-android` | Android の薄い層。NativeActivity + OpenGL ES 3。画面描画・タッチ入力・電卓の入力状態機械（`calc.rs`）・レイアウト（`app.rs`）・ストロークフォント（`font.rs`）・EGL/GL バッチ描画（`gl.rs`） |

## 描画方式の選択（フェーズ1決定）

**NativeActivity + OpenGL ES 3（EGL）で 2D を直接描く。**

- 一番軽い：UI ツールキットもシェーダコンパイラ基盤も積まず、cdylib 1本
  （フェーズ1の骨格で約 496KB）。画面は平面の図形・文字・粒だけなので
  3D 基盤の恩恵がない。
- wgpu は却下：この規模ではバイナリが数 MB 増え、依存ツリーも大きく、
  見た目の利得がゼロ。Vulkan は定型コードが電卓には過剰。
- フレームループは確保なし：状態は fx のプール、頂点は事前確保バッファへ。

## 環境

- Rust: rustup stable（この VM では 1.100.0）、ターゲット `aarch64-linux-android` 追加済み
- NDK: r27c を `~/workspace/android-build/ndk/android-ndk-r27c/` に配置
  （既存の JDK・SDK 配置は変更していない）。リンカは `.cargo/config.toml` で指定
- API レベル 26（現行 APK の minSdk と同じ）

## ビルドとテスト

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo test                                   # ホスト側テスト（計算コア + fx + 電卓入力）
cargo build -p dopagaki-android \
  --target aarch64-linux-android --release   # Android 用 .so
./build-apk.sh                               # APK 化（dist/dopagaki-calc-native-debug.apk）
```

`build-apk.sh` は WebView 版と同じ手動パイプライン（aapt2 + zipalign +
apksigner、署名は共通の debug.keystore）で、.so を strip して同梱する。
Java/Kotlin コードは無く、アクティビティは `android.app.NativeActivity`
（`android/app/AndroidManifest.xml`、lib_name = `dopagaki_android`）。
パッケージは WebView 版と同じ `com.dpsplit.dopagakicalc`、
versionCode 2 / versionName 0.2、minSdk 26 / targetSdk 34、権限は VIBRATE のみ。

## フェーズ2の状態（2026-12-09）

実装済み：

- `android_main`（android-activity クレート経由の NativeActivity）+
  EGL サーフェス。起動すると画面が出て、毎フレーム1回の描画コールで
  全 UI を描く。頂点バッチは使い回しで、フレームごとの確保なし
- 画面：式ライン＋大きな値ライン（桁数でフォントサイズ可変、3桁区切り、
  循環時は「…」）、4×6 キーパッド（最上段 C・⌫・^・HIST、2段目 %・√・÷・×、
  ＝は2行スパン、0は2列スパン）、キーパッド下の常駐バー、下部 SOUND 行。
  全体はやや上寄せで、バーとキーパッドの間に余白を広めに取った
- 文字：ストローク（線画）フォント。数字・演算子・英字約45字形を
  ポリラインで描く方式を採用（理由は `font.rs` 冒頭に記録）。
  ラスタフォント化する場合は `draw_text` の API の裏側で差し替え可能
- 入力：タッチはレイアウト格子で判定（判定位置は演出で動かさない）。
  押下 → `calc.rs` の入力状態機械 → core の `evaluate` に接続。
  モックアップの入力規則を移植済み：＝後の演算子継続・数字での新規開始、
  定数計算（＝押し直し）、√ は末尾セグメント／結果へ、% は末尾セグメント
  ／結果を 1/100、12桁キャップ、ドット重複ガード、演算子の置き換え、
  エラー状態と復帰、履歴（最大30件・HIST でパネル表示・タップで再利用）
- キー押下の視覚反応：押したキーが一瞬縮小＋増光する（判定は不動）
- ブロック崩し：常駐バーそのものがモード切替（押すと開始、もう一度
  押すと打ち出し、そのままドラッグでパドル移動）。玉がキーに当たると
  そのキーが実際に入力される（C・⌫・HIST は跳ね返るだけ）。壁は左右と
  表示欄下端（計算結果より上には行かない）、落ちるのは下だけ。
  ゲーム中はキーが中心から 0.78 倍に縮小（当たり判定も縮小側）。
  アイテムはキー命中時 2%（玉が2個以上の間は出現なし）、真下に落下、
  バーで拾うと発動。効果は定番3種のみ：バー 1.5 倍（全ての玉を落とす
  まで）／玉の分裂・増殖（倍増・上限5個、落ちた玉は消え、最後の1個
  だけ待機に戻る）／バーから玉2つ発射。値に触る効果は入れていない
- fx のアイテム効果は定番3種に差し替え済み。旧仕様の「値×2」前提だった
  fx→core 依存は、新仕様ではアイテムが値に触らないため不要になり、
  core との接続点はアプリ層（玉のキー命中 → 電卓入力）に置いた

未確認：この環境には実機もエミュレータも無いため、起動・描画・タッチの
実機確認はできていない。静的確認の範囲は、ホスト側テスト全29件通過、
Android 向けクロスビルド成功、APK の badging（パッケージ・権限・SDK）、
同梱 .so のエクスポート（`ANativeActivity_onCreate`）と NEEDED
（libEGL / libGLESv3 / libandroid 等）まで。

## 音・振動の経路（設計メモ、実装はフェーズ3）

- 音：AAudio（NDK ネイティブ API、API 26+）でモックアップの WebAudio
  合成音を移植するのが本命。Java 側 MediaPlayer / SoundPool はレイテンシと
  起動コストで不利。SOUND トグルの状態は現在 `App.sound_on` に保持済み
- 振動：JNI 経由で Vibrator を叩くか、API 26+ の VibrationEffect を
  同じく JNI で呼ぶ。NativeActivity からは `AndroidApp` の JNI 環境が
  使える（android-activity が提供）。権限 VIBRATE はマニフェスト済み
- ピッチ段上げ（結果ごとに最大6段、Cでリセット）は `CalcState` と
  `FxState.pitch_stage` に同期済みで、音の実装はこれを読むだけ

## フェーズ3への引き継ぎ

- 演出の全面移植：飛来・着地の反動、途中結果の畳み込み演出、×÷リピート、
  小出し払い出し、インパクトフレーム（順序は「インパクト → 吹き飛び →
  最高演出 → 復帰フェードイン」）、スキャッター、エラー演出、色格付け。
  `CalcEvent`（Result / Error / repdigit / repeating）がフックになる
- 音と振動の実装（上記メモ）
- ゲームパラメータの最終照合：モックアップ側はその後も調整が続いている
  （キーの縮小率、アイテム落下速度、バーとキーパッドの間隔など）。
  フェーズ3着手時に最新モックアップと数値を突き合わせてから移植する
- SOUND 状態の永続化（モックアップは端末に記録して次回も維持）

## 計算コアの移植と照合

- 移植元：モックアップ JS の `dParse / dNorm / dAdd / dMul / dDiv / dPow /
  tokenize / evaluate / divisionRepeats / floatToDecStr`
  （`~/workspace/android-build/app/src/main/assets/index.html` 内）
- 規則は JS と同一：小数12桁で四捨五入（半分は切り上げ側）、末尾ゼロ除去、
  ^ は ×÷ より優先で右結合、整数の指数は厳密計算（指数 ±999・桁数300ガード）、
  小数の指数は f64 近似を12桁に丸め、0割りはエラー、割り切れない割り算は
  repeating フラグで通知
- 照合：モックアップの JS 関数そのものを Node で実行した40ケース
  （0.1+0.2=0.3、2^3^2=512、1/3 の循環判定、2^100、エラー系ほか）と
  Rust 側の出力を全件一致確認（`crates/dopagaki-core/tests/js_parity.rs`）

## フェーズ2への引き継ぎ（フェーズ1時点の記録・実施済み）

- `dopagaki-android` に `android_main`（android_native_app_glue）を実装し、
  EGL サーフェスを開いて fx の状態を描く。タッチ入力はキーの格子判定
  （判定位置は演出で動かさない）へ接続する
- fx に dopagaki-core 依存を戻し、アイテム効果（×2 など）を Dec で計算する
  → 新仕様（定番3種）ではアイテムが値に触らないため依存は不要になった
  （フェーズ2の状態を参照）
- 文字描画（数字・記号のグリフ）と音・振動の経路はフェーズ2で設計する
- APK 化（.so の同梱と署名）は既存の手動パイプライン
  （`~/workspace/android-build/app/build.sh`）を流用できる
