# ft8-embedded クレート仕様書

対象は `ft8-embedded` 0.1.0 の現在の実装です。Raspberry Pi 4以降での利用を想定し、FT8の受信PCMの復号と送信用PCMの生成を提供します。クレートは `no_std + alloc` で、アロケータとポインタ幅のアトミック演算を備える環境が必要です。Rust 1.93以降、Edition 2024、GPL-3.0-onlyです。依存先は隣接する [mfsk-core の作業ツリー](../mfsk-core) です。

## PCMと時刻

| 項目 | 仕様 |
|---|---|
| サンプリング周波数 | 8,000 Hz（`SAMPLE_RATE`） |
| サンプル形式 | モノラルの符号付き16ビットPCM。受け渡しは `i16` のスライス |
| スロット長 | 15秒、120,000サンプル（`SLOT_SAMPLES`）、240,000バイト |
| スロット境界 | UTCの毎分0、15、30、45秒。呼び出し側で音声と境界を合わせる |
| 周波数の基準 | 音声帯域のFT8最低トーン。単位はHz |

オーディオ機器の入出力、サンプルレート変換、受信時刻の同期、無線機の送受切り替えは呼び出し側で行います。チャンクにはヘッダー、時刻、サンプル番号を付けません。

## 受信

```rust
impl Ft8Decoder {
    pub fn new() -> Self;
    pub fn decode(&mut self, pcm: &[i16]) -> Option<SlotResult>;
    pub fn preview(&self) -> Option<SlotResult>;
}

pub struct SlotResult {
    pub messages: Vec<DecodedMessage>,
}

pub struct DecodedMessage {
    pub text: String,
    pub snr_db: f32,
    pub freq_hz: f32,
}
```

`preview` は、現在のスロットで `EARLY_DECODE_SAMPLES`（13.3 秒）以上を
受け取った時点で Fast 復号の速報を返します。PCM や確定結果のキューを
消費しないため、そのまま `decode` に残りのチャンクを渡して Deep 復号
の確定結果を取得できます。速報はスロットにつき一度呼ぶ想定です。

新しい受信器の最初のサンプルをUTC境界に合わせ、以降のPCMを取得順に欠落なく渡します。入力チャンクの長さは任意です。音声の欠落で同期を失った場合は、次のUTC境界で受信器を作り直します。受信器に時刻を追跡する状態はないため、結果に時刻を付ける場合は呼び出し側でスロット順に対応付けます。

| 状態 | `decode` の結果 |
|---|---|
| 完了済みの結果がなく、120,000サンプルに未到達 | `None` |
| スロットを処理し、本文を取り出せた局がある | `Some(SlotResult)`。局ごとに本文、推定SNR、最低トーン周波数を返す |
| スロットを処理し、返せる本文がない | `Some(SlotResult)`。 `messages` は空 |
| 一度に複数スロットが完成 | 同期的に全スロットを処理し、最も古い結果を返す。残りは `decode(&[])` で順に取得 |

境界をまたいだPCMは次のスロットへ持ち越します。スロット内のメッセージの順序に保証はありません。探索帯域は200～3000 Hzで、復号にはDeepを使います。交信相手の情報は入力しません。Deep内部ではCQの既知ビットを使った再試行も行います。

復号処理はスロット分のPCMがそろった呼び出しで同期的に行います。連続受信ではオーディオのコールバックからPCMをキューに渡し、受信器を別スレッドで実行します。直後の送信スロットへの応答期限は保証されません。Raspberry Pi実機での所要時間は未計測です。

## 送信

チューン用の無変調信号は `TuneTone::new(frequency_hz)` で音声周波数を指定し、
`render(peak, &mut pcm)` で 8 kHz のモノラル PCM に単一トーンを書き込みます。同じ
`TuneTone` をチャンク間で使うと位相が連続します。音声出力と PTT は
呼び出し側が管理します。

```rust
pub fn encode(
    message: &str,
    frequency_hz: f32,
    pcm: &mut [i16],
) -> Result<(), SlotEncodeError>;
```

`message` にFT8メッセージ1件を渡し、`pcm` に120,000サンプルの書き込み先を指定します。成功時はバッファ全体を上書きし、前後の無音を含む15秒スロットを生成します。波形はスロット開始から約0.5秒後に始まり、指定振幅は12,000です。周波数をずらす場合は、オフセットを加えた後の最低トーン周波数を指定します。生成済みPCMは送信スロットのUTC境界から再生し、オーディオ機器の要求に合わせて分割できます。

| エラー | 条件 |
|---|---|
| `InvalidOutputLength` | 出力バッファが120,000サンプル以外 |
| `InvalidFrequency` | 周波数が有限でない、0 Hz以下、または周波数に50 Hzを加えた値が4,000 Hz以上 |
| `Message(EncodeError)` | 基盤のエンコーダーがメッセージを符号化できなかった |

エラー時は出力バッファを変更しません。

## 補助API

| API | 役割 |
|---|---|
| `decode_slot(audio, depth, context)` | 完成済みスロットを一括復号する。探索量を `Fast`、`Balanced`、`Deep` から選び、必要に応じて `ApContext` を指定できる。結果は `Reception` で、時刻差や復号方式も参照できる |
| `encode_frame(message)` | FT8の79トーンを持つ `Frame` を生成する |
| `render_tx(frame, tone0_hz, offset_hz, amplitude, output)` | 同じフレームをオフセットや振幅を指定して波形化する。出力には `frame.samples()` 個のサンプルが必要で、スロット内の配置位置は `frame.start_sample()` を使う |

## 使用例

以下では、取得順に並び、最初のチャンクがUTC境界にそろった `chunks` を呼び出し側から受け取ります。

```rust
use ft8_embedded::{Ft8Decoder, SLOT_SAMPLES, SlotEncodeError, encode};

fn run(chunks: &[&[i16]]) -> Result<(), SlotEncodeError> {
    let mut receiver = Ft8Decoder::new();
    for chunk in chunks {
        if let Some(slot) = receiver.decode(chunk) {
            for row in slot.messages {
                println!("{:.1} Hz  {:.1} dB  {}", row.freq_hz, row.snr_db, row.text);
            }
        }
    }
    while let Some(slot) = receiver.decode(&[]) {
        for row in slot.messages {
            println!("{:.1} Hz  {:.1} dB  {}", row.freq_hz, row.snr_db, row.text);
        }
    }

    let mut tx_pcm = vec![0; SLOT_SAMPLES];
    encode("CQ K1ABC FN42", 1500.0, &mut tx_pcm)?;
    // 送信スロットのUTC境界から tx_pcm を再生する。
    Ok(())
}
```

復号感度の比較条件とPC上の計測結果は別紙に記載しています。[検証記録](benchmarks/README.md)

## 中間レベルAPIと自動交信

`ft8_embedded::sequence` は、受信結果から次に送る文と音声周波数を決定します。受信スロットの時刻管理、送受の偶奇、PCM再生、PTT、ログへの保存はアプリ側で行います。

1. `Settings` に自局コールサイン、4文字グリッド、送信周波数、交信形式、再送上限、1交信で停止するかを設定し、`Sequencer::new(settings)` を呼びます。
2. `start_cq()` でCQを開始します。特定局へ応答する場合は、その局の `DecodedMessage` を `select()` に渡します。
3. 受信スロットごとに `receive(&slot)` を呼びます。送信する場合は `next_tx()` の文と周波数を `encode()` に渡します。
4. 実際に送信が終わったときに `transmitted()` を一度呼びます。送信できなかったスロットでは呼びません。完了した交信は `take_contact()` で取り出し、不要な送信案は `stop()` で取り消せます。

再送上限に達すると送信案は消えますが、相手からの返事は、その後も `receive()` 40回分まで受け付けます。速報と確定結果を両方渡す場合は約5分です。返事が来ると、送信済みのレポートを保ったまま途中から再開します。CQの再送上限に達した場合は、自局宛てに呼んだ局へ応答します。待っている相手は `late_answer_from()` で確認でき、CQの後は `*` です。`stop()`、`start_cq()`、`select()` を呼ぶと待つのをやめます。

操作者が選んだ行には `select_manually()` を使います。CQやグリッドに加え、`R-15` や `RR73` のような途中の文からも交信を続けます。交信済みの相手がR付きレポートを再送した行を選ぶと、二重に記録せず `RR73` を送り直します。`RR73`、`RRR`、`73` の行は、その相手からレポートを受信済みの場合だけ選べます。

`Settings::single_shot` を `false` にすると、交信の完了後や再送上限の後にCQへ戻ります。`set_single_shot()` で実行中に切り替えられます。

### JTDXの設定との対応

`Settings::set_jtdx_preset(mode)` はJTDX 2.2.159のモード番号を、このクレートで利用できる選択設定へ変換します。番号と開始条件は配布ソースの `mainwindow.cpp` と `mainwindow.ui` で確認しました。

| モード | このクレートでの動作 |
|---|---|
| 0 | 相手局を手動選択する |
| 1 | 完了した受信スロットの復号一覧で最初の自局宛て候補を選ぶ |
| 3 | 完了した受信スロットの自局宛て候補からSNR最大の局を選ぶ |
| 7 | モード3と同じ選択を行い、自局宛て候補がなければCQも探索する |
| 2 | TXスロットの境界までに復号した自局宛て候補を比較して選ぶ |
| 6 | モード2と同じ締切で、自局宛ての候補がなければCQも探索する |

`AutoSeq` を直接指定すると、SNR最小の候補も優先できます。再送上限と1交信での停止は独立した設定です。モード1の選択順は受信結果の並び順です。モード2・6ではサーバーが速報と確定結果を締切まで取り込み、TX境界で `best_caller` の候補を確定します。JTDX固有の優先局リストには対応していません。[JA4JOEのJTDX運用記事](https://ja4joe.livedoor.blog/archives/16922185.html)

### 新年のQSOパーティ

`Exchange::NewYearParty { name: "TARO" }` を選ぶと、自局の送信CQは `CQ NYP` になります（`cq_scope` が `NP` なら `CQ NP`）。CQ探索を有効にした場合は `CQ NP` と `CQ NYP` に応答します。手動で選ぶ場合は、ほかのCQにも応答できます。レポート交換の後は `RRR` を使って名前交換を続け、自局の名前を `OP TARO 73` の形式で送ります。名前は英大文字・数字の1〜8文字です。8文字の場合は名前と `73` の間の空白を省き、`OP TAROYAMA73` の13文字で送ります。同じ形式を受信した場合、末尾の `73` を除いた8文字を名前として扱います。[JH4VAJのQSOパーティ運用例](https://www.jh4vaj.com/archives/15479)

相手の名前は、`OP JIRO 73`、`OP JIRO HNY73`、`JIRO 73`、`XYZ/JIRO 73`、`XYZ JIRO 73` など、手入力でよく使われる形式から読み取ります。サフィックスかコールサインで始まらない形式は、相手の周波数から10 Hz以内の場合だけ採用します。同一周波数に別局がいる場合は誤認の余地があります。意味のあいまいな文からは名前を取りません。

自局の名前を規定回数送った後、次の受信スロットの速報（`receive()` 1回分）までに相手の名前が届かなければ、`XYZ UR NAME?`（`XYZ` は相手のサフィックス）で尋ねます。尋ねるのは2回までです。相手が別の局を呼び始めたら、尋ねるのをやめます。名前を受信できなくても、レポートの交換が済んでいれば、名前なし（`name: None`）の交信結果を返します。待っている間に停止、CQ、別局の選択をした場合も同じです。相手が `R-08` を繰り返した場合は `RRR` を、`RRR` や `UR NAME ?` を送ってきた場合は自局の名前を、`max_repeats` 回まで送り直します。[JA4JOEの名前付き73の運用例](https://ja4joe.livedoor.blog/archives/30193895.html)

ネットワークサービスとLazarusクライアントは別紙に記載しています。[設定と操作](lazarus/README.md)、[プログラム間API](API.md)

### 移動局と特別局のコールサイン

`JA1ABC/1` や `KH0/KC0W` のようなコールサインは、メッセージの一方をハッシュで送ります。`Ft8Decoder` は受信したコールサインを `HeardCalls` に覚え、以後の受信文のハッシュを `<JA1ABC/1>` のように戻します。覚えていないものは `<...>` です。スロットごとに受信器を作り直す場合は、`calls()` で取り出して `with_calls()` に渡します。自局宛ての呼び出しを読むには、スロットごとに自局のコールサインを `insert()` してください。`Sequencer` は `<JA1ABC/1> JO3ALT -12` の形で送信します。自局が移動局などの長いコールサインで運用することには対応していません。

### 自動スロット運転

中間レベルの `slot::SlotScheduler` は、UTC Unixミリ秒と送信案の有無から `Action::Receive` または `Action::Transmit` を返します。受信許可と送信許可を別々に管理し、1スロットに対して最大1回だけ動作を返します。固定の偶奇のほか、直近の受信スロットから送信の偶奇を選べます。スケジューラは時刻を取得したり、オーディオやPTTを操作したりする必要がなく、任意の時刻を渡してテストできます。

RustサーバーはこのAPIと `sequence::Sequencer` を組み合わせて使用します。録音、復号、Hamlibと音声出力の処理は、操作要求とは別のスレッドで行います。ライブ入力はWindowsで約14.5秒、Linuxで14秒を取得し、残りをゼロで補ってDeepへ渡します。次の送信文は速報で決め、Deepで新たに見つかった行は後から反映します。次の送信期限を越えた場合は送信を見送り、次の適格スロットに再度判断します。[GUI・設定・通信手順](lazarus/README.md)

`sequence::QsoOptions` はCQのグリッド、応答時のグリッド、方向CQ、RRR、段階ごとの再送上限、探索制限を指定します。GUIは変更があった場合だけ、認証済みの `SETUP` でサーバーに渡します。サーバーは許可項目のみを設定ファイルに反映し、検証に通った場合に再起動します。各項目の意味、JTDXに対する対応範囲、別ホスト接続時の手順は別紙に示します。[ネットワーク運用仕様](lazarus/README.md#cqと交信シーケンスの設定)
