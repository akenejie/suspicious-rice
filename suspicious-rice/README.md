# suspicious-rice

Panasonic「自動計量IH炊飯器 SR-AX1」を KitchenPocket KAPF クラウドAPIで操作するCLI。
**Panasonic製アプリが実際に送るエンドポイントのみ**を使う。

## 機能

| コマンド | 内容 |
|---|---|
| `reserve` | 合数・炊き方（銀シャリ3種/カレー用/おかゆ）・炊き加減・炊き上げ完了時刻を指定して予約 |
| `status` | 炊飯器の状態（炊飯中/保温/エラー等）+ 米残量 + 水残量の照会 |
| `setremaining` | 残量スナップショット「米○合 × 水○合」の記録 |
| `properties` | `--how` に指定できる米の種類・炊き方の一覧 |
| `cancel` | 炊飯予約のキャンセル |
| `config` | 設定の表示 (`show`) と jsonの削除 (`reset`)。トークン発行は **suspicious-rice-login** (別プロジェクト) |

監視ループ（watch）・炊飯履歴CSV・予約の楽観帳簿は廃止。全コマンド単発動作で待機時間なし。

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
| POST | `https://auth.digital.panasonic.com/oauth/token` | トークン発行/更新（refresh_token / password グラント） |

アプリに存在しないリクエストは一切送らない。`operationStatus` レスポンスの
`remainingAmount {rice, water}` フィールドは元々エンティティに存在するがアプリ未使用のため、
**表示のみで state 更新には使わない**。

## 米残量・水残量の仕様

### 米残量 = クラウド準拠（単位は g / %）

- APIの正式単位は **`remainingAmount` [g] (0..2000、米タンク満タン2kg)** と
  **`remainingAmountRatio` [%] (0..100)**。公式仕様は「米タンク容量（約）2kg」「水タンク容量（約）600ml」
  (https://panasonic.jp/suihan/products/SR-AX1/spec.html)
- **「合」は公式単位ではない**（1合=150g は一般的な慣習換算。1合の正式定義は180ml）。
  合表示は参考値
- クラウドが炊飯量に連動して自動減算する（アプリと同じ）
- UIはシークバー 0..2000 = タンク目盛り 1kg/2kg に対応（apk解析済み）

### 水残量 = ローカル推定（単位は 合）

- 水のクラウドAPIは存在しないため、**「米残量 × 水残量」の組（スナップショット）を1つだけ
  suspicious-rice.json に保持**する（履歴なし）
- `status` のたびにクラウドの米残量を取得し:
  - **減っていれば炊飯消費** → 水も減算（消費1合につき `water_gou_per_gou_normal` 合、硬さで±10%）
  - **増えていれば補充** → 水は据え置き（補充したら `setremaining --water` で更新）
- 消費量が**直近のCLI予約の量と一致**すればその予約の炊き加減で水推定、不一致なら本体炊飯とみなして
  ふつう（±0%）で推定する（last_reserve は1スロットのみのメモで履歴ではない）
- 初期値: タンク満タン=2合（実測準拠）、1合の炊飯で1合消費（`water_gou_per_gou_normal=1.0`）。
  どちらも `config.spec` で実測値に補正できる

```bash
suspicious-rice setremaining --water 2      # 満タンを記録 (ローカルのみ)
suspicious-rice setremaining --water 360ml    # ml指定 (1合=180ml 換算)
suspicious-rice setremaining --rice 2kg       # 米は g/kg/合 で指定可 (クラウドへも設定される)
suspicious-rice setremaining --clear          # 米と水のスナップショットを消す (クラウドへはPUT null)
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

## 炊き方 (--how) と硬さ (--how ID:硬さ)

実機 (SR-AX1) の `cooking-properties` レスポンスから判明した仕様:

- 米の種類は「無洗米」(riceTypeId=2) のみ。メニュー=炊き方 (howToCook) は次の5種:

| h<ID> | howToCookId | name | 量(合)範囲 | 硬さ指定 | 予約 | 炊飯時間 (0.75合/ふつう水の実測テーブル) |
|---|---|---|---|---|---|---|
| -3..3 | 1 | 銀シャリ～ふつう (数字=硬さ) | 0.5〜2.0合 | **○ (waterVolume -3〜+3)** | ○ | 0.5合=52分 / 0.75合=56分 / 1合=58分 / 1.25合=60分 / 1.5合〜=60分 |
| 4 | 20 | 早炊き | 0.5〜2.0合 | × | ○ | 40〜45分 |
| 5 | 24 | カレー用 | 0.5〜2.0合 | × | ○ | 51〜60分 |
| 6 | 40 | 全がゆ | 0.25〜0.5合 | × | ○ | 68〜70分 |
| 7 | 41 | 5分がゆ | 0.25合のみ | × | ○ | 70分 |

### 硬さ (--how -3..3) の正体

**硬さは独立メニューではなく、「銀シャリ～ふつう」(id=1) だけが持つ waterVolume オフセット (-3〜+3)**。
アプリの炊き加減シークバー (最大6段階、中央=ふつう) がそのままAPIの waterVolume に対応する:

| --how ID | waterVolume | 意味 |
|---|---|---|
| -3 | -3 | やわらかめ3 |
| -1 | -1 | やわらかめ |
| 0 | 0 | ふつう (省略時) |
| 1 | +1 | かため |
| 3 | +3 | かため3 |

- 例: `reserve now 0.75 h2` → howToCookId=1, waterVolume=+2 (0.75合を56分で炊く)
- **早炊き・カレー用・全がゆ・5分がゆは硬さ指定不可** (waterVolumeMin/Max=null)。
  これらに硬さを付けても waterVolume=0 を送る (アプリと同一挙動)
- 「かため」「やわらか」という炊き方はメニューとして存在しない → --how -3..3 で指定する

### --how の指定方法

- ローカルID (-3..7) のみ: -3..3=銀シャリ(数字=硬さ), 4=早炊き, 5=カレー用, 6=全がゆ, 7=5分がゆ
- 省略時はふつう (銀シャリ waterVolume=0)
- 対応表は `--help`、本体の生ID一覧は `suspicious-rice properties` で確認できる

## 使い方

```bash
# 初期セットアップ: ログインヘルパーで json を作成する
../suspicious-rice-login/target/release/suspicious-rice-login   # webviewログイン→デバイス選択→json書き出し
suspicious-rice setremaining --rice 2kg                        # 米タンク満タンをクラウドへ設定
suspicious-rice setremaining --water 2                       # 水タンク満タンを記録

# 明日の朝6:30に1合炊く (時刻は炊き上げ"完了"時刻、10分単位)
suspicious-rice reserve 1 h0 6:30

# 今すぐ / かため / やわらかめ / カレー用 (h<ID> 時刻 合 の順不同)
suspicious-rice reserve now 1 h2
suspicious-rice reserve now 2 h-3
suspicious-rice reserve now 1 h5
suspicious-rice properties                                # 指定できる名前・IDの一覧

# 状態と残量
suspicious-rice status

# 補充・修正 (スナップショット更新。米指定時はクラウドへも設定)
suspicious-rice setremaining --rice 2kg --water 2合

# 予約取消
suspicious-rice cancel
```

出力: 成功時 `SUCCESS ...`、失敗時 `ERROR: ...` (exit code 1)。`--dry-run` で送信せず確認。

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
      "gou_grams": 150.0,
      "water_tank_gou": 2.0,
      "water_gou_per_gou_normal": 1.0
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
  "last_reserve": { "finish_time": "06:30", "volume_gou": 1.0, "how": 2 },
  "updated_at": "..."
}
```

`--state-file` でパス変更可。`config reset` で削除。この1ファイルにトークン・デバイス・
スナップショットの全てが入るため、コピーすれば別環境へそのまま移行できる。

## ビルド

```bash
cargo build --release   # target/release/suspicious-rice
cargo test
```

## 制限・既知事項

- SR-AX1は2合炊き。米の量は炊き方ごとの範囲で検証 (銀シャリ: 0.5〜2.0、全がゆ: 0.25〜0.5)
- 硬さ (waterVolumeオフセット) は銀シャリ～ふつうのみ有効。他メニューは waterVolume=0 固定 (アプリ準拠)
- 水残量は推定値。正確な消費量は本体にしか分からないため、`notEnoughWater` フラグと
  実測での `setremaining --water` による補正を併用する
- 予約時刻は `HH:MM` のみ（当日過ぎていればサーバ側で翌日扱い）
