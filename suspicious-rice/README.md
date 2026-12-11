# suspicious-rice

Panasonic「自動計量IH炊飯器 SR-AX1」を KitchenPocket KAPF クラウドAPIで操作するCLI。
**Panasonic製アプリが実際に送るエンドポイントのみ**を使う。

## 機能

| コマンド | 内容 |
|---|---|
| `reserve` | `h<炊き方ID>` / `now\|HH:MM` / `米の量(合)` を**順不同で3つ指定**して予約・即炊飯 |
| `status` | 炊飯器の状態 (status_id / error_code) + 米残量 (クラウド) + 水残量 (ローカル推定) |
| `setremaining` | 残量スナップショット「米○g × 水○合」の記録 (米指定時はクラウドへも設定) |
| `properties` | 本体が返す米の種類・炊き方の生ID一覧 |
| `cancel` | 炊飯予約のキャンセル |
| `config` | 設定の表示 (`show`) と jsonの削除 (`reset`)。トークン発行は **suspicious-rice-login** (別プロジェクト) |

全コマンド単発動作で待機時間なし。出力は標準出力が `key=value` 行のみ (機械処理向け)、
診断・エラーはstderr。詳細は `--help`。

## 使用するAPI（すべてアプリ準拠）

| Method | Path | 用途 |
|---|---|---|
| GET | `device/registered?isIotDevice=true` | デバイス一覧（デバイス選択時のみ） |
| POST | `rc/devices/properties/operationStatus` | 状態取得 |
| POST | `rc/products/cooking-properties` | メニュー一覧 |
| POST | `rc/devices/actions/cooking` | 炊飯予約/即炊飯 |
| POST | `rc/devices/actions/reservationCancel` | 予約取消 |
| POST | `rc/products/favorite` | 炊飯メモリ取得（favoriteNo/riceBowlの転記元、予約時に使用） |
| POST | `rc/products/remaining-amounts/rice` | 米残量取得 |
| PUT | `rc/products/remaining-amounts/rice` | 米残量設定（null=残量表示停止。アプリの「残量表示を止める」と同じ） |
| POST | `https://auth.digital.panasonic.com/oauth/token` | トークン発行/更新（refresh_token グラント） |

アプリに存在しないリクエストは一切送らない。`operationStatus` レスポンスの
`remainingAmount {rice, water}` フィールドは元々エンティティに存在するがアプリ未使用のため、
**表示のみで state 更新には使わない**。

## 米残量・水残量の仕様

### 米残量 = クラウド準拠（単位は g / %）

- APIの正式単位は **`remainingAmount` [g] (0..2000、米タンク満タン2kg)** と
  **`remainingAmountRatio` [%] (0..100)**。公式仕様は「米タンク容量（約）2kg」「水タンク容量（約）600ml」
  (https://panasonic.jp/suihan/products/SR-AX1/spec.html)
- **「合」は公式単位ではない**。合換算は実測レート **154.4g/合** (3回の炊飯実測による換算)
  による参考表示。1合の公式定義 (180ml) とは無関係
- クラウドが炊飯量に連動して自動減算する（アプリと同じ）

### 水残量 = ローカル推定（単位は 合 / ml）

- 水のクラウドAPIは存在しないため、**「米残量 × 水残量」の組（スナップショット）を1つだけ
  suspicious-rice.json に保持**する（履歴なし）
- **本体は0.25合単位でしか炊けない**ため、水残量は0.25合単位で扱う:
  - `setremaining --water` は **0.25合の倍数のみ受付** (例: 2, 0.5, 600ml, 150ml)
  - `status` / `setremaining` の表示は0.25合単位に丸め (スナップショット自体は変更しない)
  - `setremaining --rice` で水を推論する場合も0.25合単位に丸めてから記録する
- `status` のたびにクラウドの米残量を取得し:
  - **減っていれば炊飯消費** → 水も減算 (**炊き方不問、米1合の消費=水1合の固定レート**)
  - **増えていれば補充** → 水は据え置き（補充したら `setremaining --water` で更新）
- 換算はタンク基準: **タンク600ml=2合、1合=300ml**。どちらも `config.spec` で補正できる

```bash
suspicious-rice setremaining --water 2      # 満タンを記録 (ローカルのみ、裸数値=合)
suspicious-rice setremaining --water 300ml  # ml指定 (1合=300ml 換算、0.25合の倍数のみ)
suspicious-rice setremaining --rice 2kg     # 米は g/kg/合 で指定可 (クラウドへも設定される)
suspicious-rice setremaining --clear        # 米と水のスナップショットを消す (クラウドへはPUT null)
```

## トークン管理

トークン・デバイス・残量スナップショットは **1つの `suspicious-rice.json`**（実行ファイルと同じ
ディレクトリ、0600）に保存する。トークンの発行は **別プロジェクト `../suspicious-rice-login`**
(webview でログイン → トークン発行 → 対話でデバイス選択 → jsonを書き出す) が担当し、
本体には発行系コマンドは存在しない。

```bash
# 初回: ログインヘルパーで suspicious-rice.json を作成する
../suspicious-rice-login/target/release/suspicious-rice-login

# 期限切れ時: refresh_token により自動更新される (コマンド実行時に透過的に行われる)
# refresh_token 自体が失効した場合のみ、もう一度 suspicious-rice-login を実行する
```

- **自動更新**: `refresh_token` と `token_expires_at`（発行時刻+expires_in-5分）を保存し、
  コマンド実行時に期限切れなら refresh_token グラントで自動更新・保存する。Auth0の応答に
  新しい refresh_token（ローテーション）があればそちらに差し替える
- password grant (ROPG) は Panasonicテナントで無効確認済み (`403 Grant type 'password' not
  allowed`)。ログインは PKCE + webview で行う (詳細は suspicious-rice-login/README.md)
- **jsonの手動用意も可**: 別環境から `suspicious-rice.json` をコピーすれば移行完了。
  形式は下記の suspicious-rice.json の節を参照
- `config reset` で json を削除 (トークン・デバイス・スナップショット全消し)

## 炊き方 (h\<ID\>) と硬さ

実機 (SR-AX1) の `cooking-properties` レスポンスから判明した仕様:

- 米の種類は「無洗米」(riceTypeId=2) のみ。メニュー=炊き方 (howToCook) は次の5種:

| h\<ID\> | howToCookId | name | 量(合)範囲 | 硬さ指定 | 予約 | 炊飯時間 (ふつう水の実測テーブル) |
|---|---|---|---|---|---|---|
| -3..3 | 1 | 銀シャリ～ふつう (数字=硬さ) | 0.5〜2.0合 | **○ (waterVolume -3〜+3)** | ○ | 0.5合=52分 / 0.75合=56分 / 1合=58分 / 1.25合=60分 / 1.5合〜=60分 (硬さでも変動) |
| 4 | 20 | 早炊き | 0.5〜2.0合 | × | ○ | 40〜45分 |
| 5 | 24 | カレー用 | 0.5〜2.0合 | × | ○ | 51〜60分 |
| 6 | 40 | 全がゆ | 0.25〜0.5合 | × | ○ | 68〜70分 |
| 7 | 41 | 5分がゆ | 0.25合のみ | × | ○ | 70分 |

### 硬さ (h-3..h3) の正体

**硬さは独立メニューではなく、「銀シャリ～ふつう」(id=1) だけが持つ waterVolume オフセット (-3〜+3)**。
アプリの炊き加減シークバー (最大6段階、中央=ふつう) がそのままAPIの waterVolume に対応する:

| h\<ID\> | waterVolume | 意味 |
|---|---|---|
| h-3 | -3 | やわらかめ3 |
| h-1 | -1 | やわらかめ |
| h0 | 0 | ふつう |
| h1 | +1 | かため |
| h3 | +3 | かため3 |

- 例: `reserve now 0.75 h2` → howToCookId=1, waterVolume=+2 (0.75合を56分で炊く)
- **早炊き・カレー用・全がゆ・5分がゆは硬さ指定不可** (waterVolumeMin/Max=null)。
  これらの炊き方では waterVolume=0 を送る (アプリと同一挙動)
- 「かため」「やわらか」という炊き方はメニューとして存在しない → h-3..h3 で指定する

### h\<ID\> の指定方法

- ローカルID (-3..7) のみ: -3..3=銀シャリ(数字=硬さ), 4=早炊き, 5=カレー用, 6=全がゆ, 7=5分がゆ
- `reserve` の3引数 (h\<ID\> / now\|HH:MM / 米の量) は**すべて必須・順不同**。
  今すぐ炊飯は `now` を明示する (誤確定による即炊飯を防ぐため省略不可)
- 対応表は `--help`、本体の生ID一覧は `suspicious-rice properties` で確認できる

## statusの出力

`status_id` と `error_code` は数値・記号のみで出力する (日本語は出力しない)。

### status_id (本体の状態)

| status_id | 状態 | 備考 |
|---|---|---|
| 1 | 待機中 | |
| 2 | 本体操作中 | 本体操作が優先されアプリ/CLIからの送信は不可 |
| 3 | 炊飯中 | あと約n分 |
| 5 | 炊飯中 | 炎き上げ時刻表示 |
| 6 | 保温中 | |
| 8 | お手入れ中 | |
| 9 | 予約中 | |
| 10 | 炊飯中 | |
| 11 | 炊飯完了 | |

(4=調理中(レシピ)/7=不明 はAX1では未使用)

### error_code (本体のエラー、error=true時のみ)

`deviceErrorType` + `deviceErrorNumber` の組 (Typeが変わればエラー内容も変わる):

| error_code | 意味 |
|---|---|
| U46 | 水残量不足 「●水タンク内の水が不足しています。→水を補充して、「START」ボタンを押してください。」 |

その他の番号は本体の表示 / 取扱説明書を参照。`not_enough_water=true` / `not_enough_rice=true`
は米・水の残量不足フラグ。

## 使い方

```bash
# 初期セットアップ: ログインヘルパーで json を作成する
../suspicious-rice-login/target/release/suspicious-rice-login   # webviewログイン→デバイス選択→json書き出し
suspicious-rice setremaining --rice 2kg                        # 米タンク満タンをクラウドへ設定
suspicious-rice setremaining --water 2                         # 水タンク満タンを記録 (裸数値=合)

# 明日の朝6:30に1合炊く (時刻は炊き上げ"完了"時刻、10分単位)
suspicious-rice reserve 1 h0 6:30

# 今すぐ / かため / やわらかめ / カレー用 (h<ID> 時刻 合 の順不同)
suspicious-rice reserve now 1 h2
suspicious-rice reserve now 2 h-3
suspicious-rice reserve now 1 h5
suspicious-rice properties                                # 本体の生ID一覧

# 状態と残量
suspicious-rice status

# 補充・修正 (スナップショット更新。米指定時はクラウドへも設定)
suspicious-rice setremaining --rice 2kg --water 2

# 予約取消
suspicious-rice cancel
```

出力: 標準出力は `key=value` 行のみ。サーバエラー時は実行ファイル横の
`suspicious-rice-error.log` (JSONL) に追記。`--dry-run` で送信せず確認。

### エラー (stderr、exit code 1)

| 出力 | 意味 |
|---|---|
| `E302L017-1` | 「他の登録ユーザーが操作中ではありませんか？時間をおいてから再度お試しください。」別の端末で操作中。しばらく待ってから再実行 |
| `E302L017-2` | 「炊飯器本体の状態を確認してから再度お試しください。」本体の状態 (炊飯中・フタ開・エラー表示など) を確認してから再実行 |

409/5xx系の一時エラーは自動リトライする (15秒→30秒→45秒、本体ハートビート周期45秒を考慮)。

## suspicious-rice.json（実行ファイルと同じディレクトリ、0600）

```json
{
  "config": {
    "token": "eyJ...",
    "refresh_token": "v1...",
    "token_expires_at": "2026-11-30T01:58:00+09:00",
    "auth0_domain": null,
    "api_key": null,
    "base_url": null,
    "spec": {
      "rice_tank_g": 2000.0,
      "gou_grams": 154.4,
      "water_tank_gou": 2.0,
      "water_tank_ml": 600.0
    }
  },
  "device": {
    "appliance_id": "xxxx",
    "product_code": "...AX...",
    "nickname": "炊飯器",
    "selected_at": "..."
  },
  "rice_g": 1700.0,
  "water_gou": 1.0,
  "updated_at": "..."
}
```

- `spec.gou_grams`: 合換算レート (実測 154.4g/合)
- `spec.water_tank_gou` / `spec.water_tank_ml`: 水タンクの換算基準 (600ml=2合、1合=300ml)
- `--state-file` でパス変更可。`config reset` で削除。この1ファイルにトークン・デバイス・
  スナップショットの全てが入るため、コピーすれば別環境へそのまま移行できる

## ビルド

```bash
cargo build --release   # target/release/suspicious-rice
cargo test
```

## 制限・既知事項

- SR-AX1は2合炊き。米の量は炊き方ごとの範囲で検証 (銀シャリ: 0.5〜2.0、全がゆ: 0.25〜0.5)。
  全メニュー0.25合単位
- 硬さ (waterVolumeオフセット) は銀シャリ～ふつうのみ有効。他メニューは waterVolume=0 固定 (アプリ準拠)
- 水残量は推定値。正確な消費量は本体にしか分からないため、`notEnoughWater` フラグと
  実測での `setremaining --water` による補正を併用する
- 予約時刻は `HH:MM` の **10分単位**（当日過ぎていればサーバ側で翌日扱い）。
  10分単位でない場合は送信前にローカルでエラーになる
