# プログラム間 API

FT8 システムを構成するプログラム間の通信と、受け渡しに使うファイルをまとめます。2027年1月2日時点の実装に基づきます。操作方法は [サーバーと GUI の手順](lazarus/README.md)、Rust ライブラリの API は [クレート仕様](SPECIFICATION.md) を参照してください。

## 全体像

```text
ft8console（GUI）
  │  TCP・1行テキスト（トークン付き）
  ▼
ft8-server（libhamlib を読み込む） ──シリアル CI-V──▶ 無線機（周波数・PTT）
  │
  ├──waveIn / arecord ◀── USB 音声入力（受信）
  ├──waveOut / aplay ──▶ USB 音声出力（送信・Tune）
  └──ファイル── qso.csv / qso.adi / exchange-日付.log / 設定
```

| 経路 | 方式 | 現在の接続先 |
|---|---|---|
| GUI → サーバー | TCP、1接続1コマンド | `127.0.0.1:14532` |
| サーバー → 無線機 | libhamlib の関数を直接呼ぶ。シリアル CI-V | `COM7`、38,400 bps |
| 音声入力 → サーバー | Windows は waveIn、Linux は `arecord` | 無線機の USB 音声 |
| サーバー → 音声出力 | Windows は waveOut、Linux は `aplay` | 無線機の USB 音声 |
| GUI → サーバー | プロセスの起動と終了 | `ft8console.ini` |

GUI が無線機や音声デバイスを直接操作することはありません。

ポート番号は49151以下から選びます。49152〜65535は、Windows がほかの通信に自動で割り当てたり予約したりするため、サーバーが起動できないことがあります。

## GUI ↔ サーバー

### 形式

- 1接続で1コマンドを送ります。応答が終わるとサーバーが接続を閉じます。
- 要求は `<トークン> <コマンド> [引数]` の1行で、LF で終えます。文字コードは UTF-8 です。
- 応答の1行目は `OK ...` です。続くデータ行はタブ区切り、最後はピリオドだけの行です。
- 失敗したときの応答は、`ERR <理由>` とピリオドの2行だけです。
- 知らないデータ行は無視してください。項目は追加されることがあります。
- サーバー側のタイムアウトは、受信が3秒、送信が10秒です。要求は最大480,512バイトです。
- 接続は並行して受け付けます（同時に32まで。超えた接続は閉じます）。コマンドは1つずつ処理しますが、`STOP` は順番を待たずに音声と PTT を止める合図を出します。

```text
要求   <token> SET_SINGLE_SHOT 1
応答   OK SLOT
       RX_SLOT<TAB>17
       RX<TAB>0<TAB>5.5<TAB>2187.86<TAB>JO3ALT BG2ABC R-15
       ...
       .
```

通信は平文です。待ち受けはループバックに限り、別の PC から使う場合は SSH のポート転送などを使います。サーバーの状態は1組なので、操作する GUI も1つにします。

**通信の監視**：送信許可中に正しいトークンの要求が30秒途絶えると、サーバーは送信許可を解除します。GUI は受信中か送信許可中に `STATUS` を750 ms ごと、受信中は `LIVE_SLOTS` を90 ms ごとに送ります。

### 状態の取得

| コマンド | 動作 |
|---|---|
| `STATUS` | 共通応答（後述）を返す |
| `STATUS <RX_SLOT>` | 指定した番号と違う受信結果があれば、`WATERFALL` 行（1スロット分の PCM）も返す |
| `LIVE_SLOTS <cursor>` | Windows 専用。`cursor` より後の受信音声を `PCM<TAB>id<TAB>UTCスロット<TAB>hex` で返す。1行は100 ms。最初は `0` を渡す |
| `LIVE <cursor>` | 同じ内容を UTC スロット番号なしで返す |
| `GET_SETUP` | 変更できる設定を `CFG<TAB>key=value` で返す |
| `DEVICES` | 選べる無線機 `RIG<TAB>番号<TAB>メーカー<TAB>機種`、`SERIAL`、`AUDIO_IN`、`AUDIO_OUT` を返す。`AUDIO_IN_NOW` は今の入力の名前、`NOTE` は一覧を作れなかった理由 |
| `RIG_FREQ` | 無線機のダイヤル周波数を `FREQ<TAB>Hz` で返す |

送信中の `LIVE_SLOTS` と `LIVE` は `LIVE_BLOCKED` を返します。

### 受信と交信

| コマンド | 動作 |
|---|---|
| `MONITOR 0\|1` | 受信の停止・開始 |
| `CQ` | CQ を始める。電波を出すには送信許可が必要 |
| `SELECT <RX_SLOT> <index>` | 受信行を選ぶ。CQ なら呼び、自局宛てなら今受信したものとして続ける。`early:<UTCスロット>` の速報行も指定できる |
| `SELECT <index>` | 最新の確定結果から選ぶ（旧形式） |
| `ARM_TX 1` | 送信を許可する。`single_shot=false` で交信中でなければ CQ も始める |
| `ARM_TX 0` | 送信許可を解除する。送信中のスロットは最後まで送る |
| `STOP` / `RIG_RX` | 緊急停止。音声と PTT を切り、ダイヤルを戻し、シーケンスも止める |
| `RESET_RX` | 受信履歴とシーケンスを消し、受信と送信許可を止める |
| `SET_SINGLE_SHOT 0\|1` | 1交信で止めるか。設定ファイルにも保存する |

### 送信と無線機

| コマンド | 動作 |
|---|---|
| `SET_TX_PARITY even\|odd` | 送信スロット。`even` は毎分0・30秒、`odd` は15・45秒 |
| `SET_TX_HZ <Hz>` | 送信音声周波数、200〜3000 Hz。応答に `DIAL<TAB>Hz` が付く。`0` は無線機を読めなかったことを示す |
| `SET_INPUT_LEVEL <0-100>` | 受信音声の倍率（画面の **Input**）。保存しない |
| `SET_OUTPUT_LEVEL <0-100>` | 送信音声の出力（画面の **Output**）。旧名は `SET_TUNE_POWER` で、当面は両方使える。通常送信と Tune の両方に効き、`.level` ファイルに保存する。RF 出力の設定ではない |
| `TUNE 0\|1` | 単一トーンの停止・開始。**実際に電波が出る**。10秒で自動停止し、開始時に FT8 の送信許可を解除する |
| `RIG_SET_FREQ <Hz>` | ダイヤルを設定し、読み返して確認する。別のバンドに変わる場合は、先に送信許可を解除する |

### 設定と終了

| コマンド | 応答 | 動作 |
|---|---|---|
| `SET_NOTES <hex>` | `OK NOTES` | `ant` と `rig` だけを保存する。再起動しない |
| `SETUP <hex>` | `OK RESTART` | 設定を検証して保存し、サーバーを再起動する |
| `SET_AUTOSEQ <0\|1\|2\|3\|6\|7>` | `OK RESTART` | AutoSeq だけを変えて再起動する |
| `RESTART` | `OK RESTART` | 設定を検証して再起動する |
| `SHUTDOWN` | `OK SHUTDOWN` | 送信を止め、PTT 解除とダイヤル復元の後に終了する |

- `<hex>` は `key=value` を改行で並べた UTF-8 テキストの16進数で、最大8,192バイトです。空の値はその設定を消し、既定値に戻します。
- 再起動の完了は、`STATUS` の `SERVER_ID` が変わったことで判断します。進行中の交信、受信履歴、送信許可は消えます。
- `SHUTDOWN` の応答時点では、まだ PTT 解除の途中のことがあります。待ち受けポートが閉じると終了処理は完了です。

`SETUP` で変えられる設定は次のとおりです。トークンと待受アドレスは変えられません。

| 分類 | キー |
|---|---|
| 無線機と音声 | `rig_model`、`rig_port`、`rig_speed`、`audio_in`、`audio_out`、`tune_audio_out` |
| 局 | `call`、`grid`、`mode`（`standard` / `np`）、`name`、`ant`、`rig` |
| 進行 | `auto_seq`、`caller_priority`、`single_shot`、`search_cq`、`answer_worked`、`treat_73_as_cq`、`halt_if_peer_answers_other` |
| CQ と文 | `cq_grid`、`reply_grid`、`cq_scope`、`strict_cq_scope`、`send_rrr` |
| 回数上限 | `max_repeats`、`cq_repeats`、`answer_cq_repeats`、`answer_call_repeats`、`roger_report_repeats`、`final_repeats` |

### 試験用

設定ファイルに `test_commands=true` がある場合だけ使えます。既定では拒否します。電波を出さずに交信記録を作れるため、実運用の設定には書かないでください。

| コマンド | 動作 |
|---|---|
| `RX <hex>` | PCM を渡して復号する。1スロットに足りなければ `OK WAIT` |
| `TX` | 次の送信文を PCM にして返す。応答は `OK PCM` と `PCM<TAB>hex` |
| `SENT <文>` | 次の送信文と一致すれば、送信済みとしてシーケンスを進める。実交信と同じくログにも残る |
| `CAPTURE` | 次のスロットを録音して復号する。終わるまで応答しない |
| `PLAY <文>` | 次のスロットで送信する。Linux 専用 |

PCM の `<hex>` は、8 kHz・モノラル・符号付き16ビット・リトルエンディアンのバイト列を16進数にしたものです。1スロットは120,000サンプルです。

### 共通応答

`STATUS` と多くの操作コマンドは、同じ形で最新の状態を返します。1行目は、受信結果があれば `OK SLOT`、なければ `OK WAIT` です。`RESET_RX` は `OK RESET` を返します。

| 行 | 値 |
|---|---|
| `RX_SLOT` | 受信結果の番号。速報中は `early:<UTCスロット>` |
| `RX` | 行番号、SNR（dB）、音声周波数（Hz）、本文 |
| `AUTOSEQ` | AutoSeq のモード |
| `TX_HZ` | 送信音声周波数 |
| `PEER_NAME` | 交信相手の名前と判断した受信文。受信したスロットの間だけ |
| `WATCH_HZ` | 交信相手の音声周波数。相手がいるときと、交信が終わった受信スロットの間だけ |
| `TX` | 次に送る周波数と文。予定があるときだけ |
| `SERVER_ID` | 起動ごとに変わる識別子 |
| `SEQ_PROGRESS` | 方式（`FT8` / `NP`）、段階、確認文（`RR73` / `RRR`）、送信回数 |
| `SEQ_STEP` | 段階（`CQ` など）と、その段階で実際に送る文。段階ごとに1行。相手がいない間は、相手宛ての段階を省く |
| `SEQ_CALLS` | 自局、相手（いなければ `-`）、CQ に応答中なら `1` |
| `AUTO_RUN` | 受信許可、送信許可、動作（`IDLE` / `RX` / `TX` / `TX TEST` / `TUNE` / `TUNE TEST`） |
| `TX_PARITY` | `any` / `even` / `odd` |
| `TX_START` | 送信中、または直前の送信の UTC スロット、周波数、文。送信を始めた時点で出る |
| `TX_FAILED` | 途中で止めた、または送れなかった最後の UTC スロット |
| `TX_DONE` | 最後に送った UTC スロット、周波数、文 |
| `RX_UTC_SLOT` | 最新の受信結果の UTC スロット |
| `LEVELS` | Input と Output（%） |
| `SINGLE_SHOT` | 1交信で止めるなら `1` |
| `TX_TEST` | 送信テスト（電波を出さない設定）なら `1` |
| `TUNE_RF` | Tune で実際に電波が出る設定なら `1` |
| `RX_HISTORY`、`LIVE_PCM`、`LIVE_SLOT_IDS` | 対応している機能。`1` なら使える |
| `AUTO_ERROR` | 直近のエラー。あるときだけ |

UTC スロットは、UNIX 時刻（秒）を15で割った整数です。偶数は毎分0・30秒、奇数は15・45秒に始まります。

段階は `IDLE`（待機）、`CQ`、`GRID`（グリッドで応答）、`REPORT`（レポート）、`ROGER`（R 付きレポート）、`ACK`（RR73 / RRR）、`FINAL`（73）、`NAME`（NP の名前交換）、`DONE`（完了）です。

## サーバー → 無線機（Hamlib）

`libhamlib-4.dll`（Linux は `libhamlib.so.4`）を実行時に読み込み、関数を直接呼びます。無線機を操作するのは専用のスレッドだけで、ほかの処理はその答えを4秒まで待ちます。

| 関数 | 用途 |
|---|---|
| `rig_init`、`rig_set_conf`、`rig_open` | 設定してポートを開く |
| `rig_get_freq`、`rig_set_freq` | ダイヤルの読み取りと設定 |
| `rig_get_ptt`、`rig_set_ptt` | PTT の確認と操作。Windows の送信と Tune は `3`（データ） |
| `rig_get_mode` | `PKTUSB`（USB-D）の確認 |
| `rig_get_split_vfo` | スプリット解除の確認 |

- ポートは最初の操作のときに開き、サーバーの終了時に閉じます。開いている間、ほかのソフトは同じ COM ポートを使えません。
- 入出力エラーのとき、または3回続けて失敗したときは、ポートを閉じ、次の操作で開き直します。
- 時間切れになった操作は、順番が来ても実行しません。ただし PTT の解除は、遅れても必ず実行します。

設定は `server.conf` に書きます。

| キー | 内容 |
|---|---|
| `rig_model` | Hamlib のモデル番号（IC-7300MK2 は 3094）。空なら無線機を使わない |
| `rig_port`、`rig_speed` | `COM7` や `/dev/ttyUSB0`、ボーレート |
| `rig_conf` | そのほかの Hamlib の設定。`名前=値` をコンマで区切る |
| `hamlib` | ライブラリの場所。省略すると、サーバーと同じフォルダー、次にシステムから探す |

通常送信の順序は次のとおりです。

1. 音声出力を開き、受信状態、モード、スプリットを確認します。
2. 送信音声が約1500 Hz になるように、ダイヤルを一時的に動かして読み返します。
3. PTT を入れて確認し、音声を再生します。
4. PTT を切って受信状態を確認し、ダイヤルを元に戻します。

スロットの開始から1秒を過ぎた送信は見送ります。PTT の解除を確認できない場合は再試行し、それでも確認できなければ以後の送信を止めます。

## サーバー ↔ 音声

| 方向 | Windows | Linux |
|---|---|---|
| 受信 | waveIn で48 kHz を直接録音し、サーバー内で 8 kHz に変換 | `arecord`（8 kHz） |
| 送信 | waveOut に直接出力 | `aplay` |

サーバー内の音声は 8 kHz・モノラル・PCM16LE です。Windows の受信では、100 ms（48 kHz の4,800サンプル）ごとに、201タップの窓付き sinc フィルターで4 kHz より上を落とし、6サンプルに1つを残します。3.4 kHz までは平坦で、4.6 kHz 以上は約80 dB 下がります。

デバイス名は設定の `audio_in`、`audio_out`、`tune_audio_out` で指定します。`audio_in` には `--list-audio-in` で表示される名前のほか、以前の設定で使っていた `@device_cm_{...}\wave_{...}` 形式も使えます。

## ウォーターフォールの経路

専用の接続はなく、GUI とサーバーの TCP 接続で受信音声（PCM）を渡します。周波数分析と描画は GUI が行います。

```text
無線機 ──USB音声（48 kHz）──▶ サーバー（8 kHz に変換）──TCP──▶ GUI（分析して描画）
                                │
                                └──▶ FT8 の復号
```

1. サーバーが USB 音声を48 kHz で録音し、100 ms ごとに 8 kHz（800サンプル）へ変換します。
2. サーバーは **Input** の倍率をかけ、同じ音声を復号と GUI 用のバッファに渡します。
3. GUI は受信中でウォーターフォールの画面が開いている間、90 ms 間隔で `LIVE_SLOTS <cursor>` を送ります。`cursor` は最後に受け取った `PCM` 行の `id` で、最初は `0` です。
4. GUI は `PCM` 2行（200 ms）ごとに200〜3000 Hz を5 Hz 刻みで分析し、画面の1行として描きます。画面には300行、約60秒分が残ります。スロットをまたぐ2行は組にせず、余った1行は捨てます。`UTCスロット` が変わった位置に、スロットの区切り線を引きます。

| 項目 | 動作 |
|---|---|
| 下段の色 | 雑音の中央値との差で決める。弱い順に黒、青、緑、黄 |
| 上段のスペクトル | −100〜0 dBFS の固定軸。**Input** を変えると上下する |
| 送信中・Tune 中 | サーバーが `LIVE_BLOCKED` を返し、描画は止まる |
| 描画の遅れ | 未描画の音声が2秒分（`PCM` 20行）を超えると、古いものから捨てる。復号には影響しない |
| 送信位置の線 | クリックした周波数を `SET_TX_HZ` でサーバーに送る |
| Linux のサーバー | `LIVE_SLOTS` がないため、受信スロットの完了ごとに `STATUS <RX_SLOT>` の `WATERFALL` 行（1スロット分の PCM）から描く |

GUI は `STATUS` の応答に `LIVE_PCM<TAB>1` があるかどうかで、2つの方式を使い分けます。

## 起動と終了

### ft8-server の引数

| 起動方法 | 動作 |
|---|---|
| `ft8-server <設定ファイル>` | 起動する。省略時は `server.conf` |
| `ft8-server <設定ファイル> --check-config` | 設定を検証して終了する。問題があれば終了コードが0以外 |
| `ft8-server --list-audio-in` | 音声入力の名前を一覧表示する（Windows） |
| `ft8-server --list-tune-audio` | 音声出力の名前を一覧表示する（Windows） |

`log` に相対パスを指定すると、サーバーの作業フォルダーが基準になります。GUI から起動した場合は、設定ファイルのあるフォルダーです。

### GUI による管理

`ft8console.ini` に従います。`exe` と `config` の相対パスは GUI の実行ファイルが基準です。

| 節 | キー |
|---|---|
| `[server]` | `host`、`port`、`token`、`exe`、`config` |

- **起動**：動いているサーバーがあれば、そのまま使います。
- **終了**：`SHUTDOWN` を送り、サーバーのポートが閉じるのを待ちます。
- 接続先が `127.` で始まる場合だけ行います。

## ファイル

`exchange-日付.log` と `qso.adi` は `log` で指定した CSV と同じフォルダーに作ります。

| ファイル | 書く側 | 内容 |
|---|---|---|
| `server-tx.conf` など | 利用者、サーバー | サーバーの設定。`key=value`、UTF-8 |
| `server-tx.level` など | サーバー | Output の値（0〜100）。設定ファイルと同じ場所・名前で拡張子が `.level` |
| `ft8console.ini` | 利用者 | GUI の接続先と起動設定 |
| `ft8console.state` | GUI | 最後に使った送信音声周波数と送信スロット。再起動後に `SET_TX_HZ` と `SET_TX_PARITY` で戻す |
| `qso.csv` | サーバー | 交信ログ。BOM なし UTF-8。GUI も読み、交信済みの局を見分ける（同じパソコンの場合） |
| `qso.adi` | サーバー | LoTW などに使う ADIF。備考は入れない |
| `exchange-YYYYMMDD.log` | サーバー | やり取りの記録。日付と時刻は UTC |

### qso.csv の列

```text
utc_unix_seconds,call,sent_report,received_report,frequency_hz,band,mode,grid,start_utc_unix_seconds,remarks
```

最初の列は終了時刻、`frequency_hz` は送信 RF 周波数です。`remarks` は `ANT:... RIG:...` で、NP ではその前に、送ったコンテストナンバーと受けたコンテストナンバーが `-12TAROYAMA -08JIRO` の形で入ります。レポートと名前の間に空白はありません。相手の名前を受信できなかった場合は `?` です。

### exchange-YYYYMMDD.log の行

各行は `時刻<TAB>種類<TAB>内容` です。トークン、`SETUP` の内容、音声データは記録しません。

| 種類 | 内容 |
|---|---|
| `NAME` | 受信履歴から補った相手の名前 |
| `RX` | `early`（速報）または `new`（確定で増えた行）、UTC スロット、SNR、周波数、本文 |
| `TX` | UTC スロット、周波数、本文、`sent` またはエラー |
| `CLICK` | 選んだ受信行の本文 |
| `CMD` | 操作コマンド。失敗時は `ERR` と理由。定期的な状態取得は成功時には残さない |
| `STATE` | 送信許可、段階、相手、次の送信文など。変化したときだけ |
| `QSO` | 成立した交信の相手とレポート |

`STATE` の `late_answer` は、呼び出しを打ち切った後に返事を待っている相手です。`*` は、CQ を送り終えた後に誰からの呼び出しにも応じる状態です。
