# ft8-embedded

FT8専用のRustクレートです。受信は8 kHz・モノラル・符号付き16ビットPCMの15秒スロット（120,000サンプル）。`no_std + alloc` で動作し、ポインタ幅のアトミック演算を備えるターゲットとアロケータが必要です。[mfsk-core](https://github.com/jl1nie/mfsk-core) を基にしており、同じリポジトリの `mfsk-core` をパスで参照します。Rustのサーバー（Windows／Linux）とLazarusのGUIも同梱しています。

## 公開API

JTDXの設定を参考にした自動交信と、新年のQSOパーティの名前交換は `sequence` モジュールで利用できます。[クレート仕様書](SPECIFICATION.md#中間レベルapiと自動交信)

同梱のサーバーとGUIについては、[設定と操作](lazarus/README.md) と [プログラム間API](API.md) を参照してください。

| 関数 | 役割 |
|---|---|
| `Ft8Decoder::new()` | PCMチャンクを蓄積する受信器を作ります。 |
| `receiver.decode(pcm)` | 15秒分がそろうと同期的に復号し、本文、SNR（dB）、最低トーン周波数（Hz）を返します。 |
| `encode(message, frequency_hz, pcm)` | 指定した最低トーン周波数で、前後の無音を含む15秒分の送信PCMを生成します。 |

受信器の最初のサンプルをUTCの15秒境界に合わせ、8 kHz・モノラルの `&[i16]` を順番に渡します。結果待ちは `None` です。復号が完了して受信局が0件の場合は `Some` の `messages` が空になります。境界をまたいだサンプルは次のスロットに持ち越します。一度に複数のスロットがそろった場合は、`decode(&[])` で残りの結果を取り出せます。

チャンク受信はDeepを使用し、探索範囲は200～3000 Hzです。音声取り込みを止めずに復号する場合は、オーディオのコールバックでPCMをキューに入れ、別スレッドで `decode` を呼びます。

送信バッファの長さは `SLOT_SAMPLES`（120,000サンプル）です。送信波形はピーク振幅12,000で生成します。バッファを事前に用意し、UTCの15秒境界からオーディオ機器のバッファサイズに合わせて再生できます。

一括復号で深さや交信情報を指定する場合は `decode_slot(audio, depth, context)` を使えます。旧送信APIのトーン列生成は `encode_frame(message)` に移し、波形化の `render_tx` は引き続き使えます。

Deepは候補の周辺を200 Hzの複素信号に変換します。同期用の7トーンごとに位相を合わせ、開始時刻と周波数を推定します。OSDやAPで得た文は、再生成した58個のデータトーンの位相または電力比も確認してから採用します。復号済みの信号を引き、その後は振幅と位相を10 ms間隔で推定し直して、計5回を上限に再探索します。この処理は [mfsk-coreへの追加部分](../../mfsk-core/src/ft8/decode_block/deep.rs) にあります。crates.ioで公開されているmfsk-coreには含まれないため、このリポジトリのものを使ってください。

## 比較結果

200～3000 Hzの各15秒スロットを独立に処理した結果です。実録音は同じスロット内の重複本文を除いた件数、合成信号は本文・周波数・時刻差が正解に一致した件数です。

| 試験 | 変更前のDeep | 現在のDeep | WSJT-X 3.3.0-beta14 | JTDX 2.2.159 |
|---|---:|---:|---:|---:|
| 実録音61スロット | 1,247 | **1,541** | 1,479 | 1,502 |
| 定常信号＋白色雑音、1,152信号 | 870 | **1,085** | 1,051 | 1,007 |
| 振幅変動・周波数ドリフトあり、576信号 | 241 | **436** | 417 | 380 |
| 雑音のみ100スロットの出力 | 0 | 0 | 0 | 0 |

両ソフトが同じ本文・周波数・時刻差で復号した1,422件のうち、Deepでも一致したのは1,412件（99.3%）でした。実録音でRustだけが出した44件は正誤未確定です。最終評価の合成1,728信号に対するRustの誤出力は0件でした。実録音は調整にも使用しました。実際の電波環境すべてでの同等性や、交信履歴を使うヒント機能の性能は未確認です。

比較条件、復号結果、メモリ・所要時間、再実行手順は検証記録にあります。DeepはRaspberry Pi 4以降を想定しています。入力PCMは240,000バイトで、別途ヒープとスタックを使います。Raspberry Pi実機での所要時間は未計測です。[検証記録](benchmarks/README.md)

## ビルドとテスト

リポジトリの最上位から実行します。ビルドにはRust 1.93以降が必要です。最終行は対象のRustターゲットを導入済みの場合に実行できます。

```sh
cargo +stable test --release --manifest-path apps/ft8-embedded/Cargo.toml
cargo +stable clippy --release --manifest-path apps/ft8-embedded/Cargo.toml --all-targets -- -D warnings
cargo +stable build --release --lib --target thumbv7em-none-eabihf --manifest-path apps/ft8-embedded/Cargo.toml
```

## 現状

IC-7300MK2とWindowsの組み合わせで、通常モードの交信を確認しています。NPモードは模擬環境だけで確認しており、実際の電波での交信は未確認です。LinuxのサーバーはビルドとテストまででRaspberry Pi実機では未確認です。

送信は、免許の範囲内で、無線機の状態を見ながら行ってください。

## ライセンスと出典

GPL-3.0-onlyです。[LICENSE](LICENSE)

- **mfsk-core**（Minoru Tomobeさん、GPL-3.0-only）：復号と符号化の基盤です。そのアルゴリズムはWSJT-X（Joe Taylor K1JTさんほか）に由来します。
- **JTDX**：自動交信の選択方針と設定項目の参考にしました。
- **dxcc-json**（k0swe、Apache-2.0）：`lazarus/dxcc_entities.tsv` は、このデータから現行のDXCCエンティティを抜き出し、形式を変えたものです。
