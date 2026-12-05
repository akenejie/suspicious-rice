# suspicious-rice-login

`suspicious-rice` 用のログインヘルパー。**webview ウィンドウ (webkit2gtk) で KitchenPocket に
ログインし、リダイレクトを検知してトークンを発行、対話でデバイスを選択して
`suspicious-rice.json` を書き出して終了する**。

トークンの取得まわりを本体 (`suspicious-rice`) から完全に分離しており、本体側には
リフレッシュトークンによる自動更新ロジックしか残らない。

## 仕組み (すべてアプリと同一のリクエスト構成)

1. PKCE (code_verifier/challenge) を生成し、アプリと同じ `/authorize` URL を **webview
   (アプリのCustom Tab相当)** で開く (client_id / redirect_uri / scope / audience はすべて
   apkから判明したアプリと同一の値)
2. ユーザーがログインページでメール+パスワードを入力し reCAPTCHA を解く
3. 同意後、カスタムスキーム
   `com.panasonic.jp.kitchenpocket.auth0://auth.digital.panasonic.com/android/...?code=...`
   への遷移を `decide-policy` で検知し、ナビゲーションを止めてURLを取得 (アプリの
   RedirectActivity相当)
4. アプリと同じ `POST /oauth/token` (authorization_code + code_verifier) でトークン交換
5. 登録済みデバイス一覧を取得して対話選択 (AX炊飯器が1台だけなら自動選択)
6. **カレントディレクトリに `suspicious-rice.json` を書き出す** (既存ファイルがあれば
   残量スナップショット等を保持したままトークンとデバイスのみ更新)

デスクトップブラウザでは同意ボタンが無反応になってしまう。なぜなら、リダイレクト先がアプリ専用の
カスタムスキームでブラウザが処理できないため。webview なら自分で検知できる。

## ビルド

### Linux

```bash
sudo apt install libwebkit2gtk-4.1-dev   # webkit2gtk-4.1 の開発ヘッダ (ランタイム 4.1-0 は大半のデスクトップに入っている)
cargo build --release
```

- X11 / Wayland どちらでも動作 (GTK3バックエンド)

### Windows

```powershell
cargo build --release
```

- 追加のビルド依存は不要 (WebView2 Runtime は Windows 10/11 に同梱)
- TLSはSChannel (native-tls) を使用 (ringのwindows-gnuクロスビルド問題を回避するため
  Linux側はrustlsのまま変更なし)
- webviewバックエンドは WebView2 (Edge Chromium、tao + wry 経由)。
  Linux (gtk + webkit2gtk) とは `src/platform_*.rs` で条件コンパイルにより分離しており、
  Linux側のコードは影響を受けない
- Windows版でwebviewが使えない環境でも `--manual` でログイン可能
- 注意: ssh経由 (セッション0) で起動するとウィンドウが画面に表示されないため、
  **本体のデスクトップで直接実行すること** (ダブルクリック or ローカルターミナル)
- webkit2gtk 2.46+ のDMA-BUFレンダラ白画面バグに対し、ツール側で自動的に
  `WEBKIT_DISABLE_DMABUF_RENDERER=1` を設定する (ユーザーが設定済みなら尊重する)
- それでも白画面の場合: ターミナルに `[page]` / `[diag]` ログ (フォーム要素数) が出るので
  状況を確認。`--manual` (URLを通常ブラウザで開く方式) も利用できる
- ログインページの reCAPTCHA を実行するため、ヘッドレスでの自動認証は不可能 (Panasonicの
  ボット対策)。このため webview での人間操作が必須

## 使い方

```bash
cd suspicious-rice/           # suspicious-rice.json を置きたいディレクトリ (本体の実行ファイル横が推奨)
../suspicious-rice-login/target/release/suspicious-rice-login
# ウィンドウでログイン → 対話でデバイス選択 → ./suspicious-rice.json 完成

# 出力先を指定する場合 / デバイスを非対話で指定する場合
suspicious-rice-login /path/to/suspicious-rice.json
suspicious-rice-login --device 2
suspicious-rice-login --device ID-RICECOOKER-01

# webview が動かない環境向けフォールバック (URLを通常ブラウザで開き、
# リダイレクトURLを貼り付ける方式。画面不要)
suspicious-rice-login --manual
```

その後は本体で初期化:

```bash
suspicious-rice setremaining --rice 2kg --water 2合
suspicious-rice status
```

## トークンの更新

- 発行された `refresh_token` は本体が保存し、**期限切れ時に自動更新**される (このツールを
  再実行するのは refresh_token 自体の失効時のみ)
- 再ログインしても既存の `suspicious-rice.json` の残量スナップショット (rice_g/water_gou/
  last_reserve) と spec は保持される
- ROPG (password grant) は Panasonic テナントで無効確認済みのため、この方法 (PKCE +
  webview) がアプリ準拠の唯一のログイン手段
