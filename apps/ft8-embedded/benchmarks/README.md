# FT8復号の比較記録

`ft8-embedded` の旧Deep、新Deep、WSJT-X 3.3.0-beta14、JTDX 2.2.159を比較しました。200～3000 Hzを探索し、各15秒スロットを独立に処理しています。WSJT-Xは `jt9 -8 -d 3 -w 0 -L 200 -H 3000`、JTDXは配布版バックエンドにQt共有メモリで入力し、3サイクル・高感度設定で実行しました。Rustは同じ12 kHz PCMを8 kHzへ変換して入力しました。

実録音61スロットでは新Deepが1,541件を復号しました。参照2種類で一致した1,422件のうち、本文に加え周波数±3.125 Hzと時刻差±0.16秒の条件を満たしたのは1,412件でした。Rustだけが出した44件の正誤は未確定です。合成試験の正解数は定常信号1,152件中1,085件、振幅変動と周波数ドリフトあり576件中436件でした。調整に使っていない乱数を使い、最終評価でRustの誤出力は0件でした。雑音だけの100スロットでも出力は0件でした。

Raspberry Pi 4以降を想定し、比較結果を維持しながら処理時間を短くできた5分割の周波数探索を使用します。WSLのRyzen 9 7950X上の61スロットでDeepは中央値約1.36秒、最大約2.04秒、入力PCMを除く追加ヒープは最大約1.03 MBでした。Raspberry Pi実機の時間は未計測です。

## 再集計

リポジトリの最上位から実行します。ファイル名の `real`、`awgn`、`fading` はそれぞれ実録音、白色雑音下の定常信号、振幅変動とドリフト付きの合成信号です。同じ条件の変更前の結果は `*-baseline.json.gz` にあります。

```sh
python3 apps/ft8-embedded/tools/compare.py --read apps/ft8-embedded/benchmarks/real-deep.json.gz
python3 apps/ft8-embedded/tools/compare.py --read apps/ft8-embedded/benchmarks/awgn-deep.json.gz
python3 apps/ft8-embedded/tools/compare.py --read apps/ft8-embedded/benchmarks/fading-deep.json.gz
```

## 再実行

Qt 5開発環境とC++コンパイラを使い、JTDX 2.2.159のソースを `references/jtdx/source.tar.xz` に置いて展開します。`references` はこのリポジトリに含まれないので、WSJT-XとJTDXの実行ファイル、WSJT-X付属の録音も `tools/compare.py` の先頭にある場所へ用意してください。次の例では展開先を `/tmp` としています。合成試験にはNumPyが必要です。

```sh
tar -xf references/jtdx/source.tar.xz -C /tmp
g++ -std=c++17 -fPIC -O2 -I/tmp/jtdx-2.2.159 apps/ft8-embedded/tools/jtdx_slot.cpp $(pkg-config --cflags --libs Qt5Core) -o /tmp/jtdx_slot
cargo +stable build --release --example measure --manifest-path apps/ft8-embedded/Cargo.toml
python3 apps/ft8-embedded/tools/compare.py --rust apps/ft8-embedded/target/release/examples/measure --jtdx /tmp/jtdx_slot --output /tmp/real.json
```

合成入力を試す場合は、最後のコマンドに `--synthetic 96 --noise 100 --seed 868` または `--synthetic 48 --fading --seed 1322` を追加します。旧Deepを使う場合は `--baseline` を追加します。
