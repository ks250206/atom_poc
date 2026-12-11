# AtomS3 + ENV IV

M5Stack AtomS3（C123）とENV IV（U001-D）用のRust Embassyファームウェアです。SHT40の温度と相対湿度を1秒ごとに計測し、内蔵LCDとUSBシリアルに出力します。SHT40のCRCを検証し、I²CエラーやCRC不一致が起きた場合は、LCDに `--`、シリアルにエラーを表示して次の周期に再試行します。

## 接続

ENV IVとAtomS3の側面のGroveポートを付属の4ピンケーブルでつなぎ、AtomS3をデータ通信対応のUSB-CケーブルでMacに接続します。SHT40の7ビットI²Cアドレスは `0x44`、バス速度は100 kHzです。このファームウェアの計測対象はSHT40の温湿度です。

| ケーブル | AtomS3 | ENV IV |
| --- | --- | --- |
| 黒 | GND | GND |
| 赤 | 5 V | 5 V |
| 黄 | GPIO2 | SDA |
| 白 | GPIO1 | SCL |

[AtomS3のピン配置](https://docs.m5stack.com/en/core/AtomS3) · [ENV IVのピン配置](https://docs.m5stack.com/en/unit/Unit_ENV-IV)

## macOSでビルドと書き込み

初回は `rustup` のある環境で、EspressifのXtensaツールチェーンと `espflash` をインストールします。検証に使ったツールチェーンは `1.100.0.0` です。 [Espressifのインストール手順](https://docs.espressif.com/projects/rust/book/getting-started/toolchain.html)

```sh
cargo +stable install espup --locked
espup install --targets esp32s3 --toolchain-version 1.100.0.0
brew install espflash
```

ビルドします。

```sh
source "$HOME/export-esp.sh"
cargo build --release --locked
```

接続したAtomS3に書き込み、そのままUSBシリアルを表示します。ESP機器が複数ある場合は `espflash list-ports` でポートを確認して `ESPFLASH_PORT` を指定します。

```sh
cargo run --release --locked
```

モニターは `Ctrl+C` で終了します。Macで書き込み後に `waiting for download` と表示された場合は、モニターを終了し、以下のようにDTRとRTSを無効にしてシリアルを開きます。`/dev/cu.usbmodem1101` は `espflash list-ports` に表示されたポートに置き換えます。このコマンドには `uv` が必要です。終了は `Ctrl+]` です。

```sh
uvx --from pyserial pyserial-miniterm --dtr 0 --rts 0 /dev/cu.usbmodem1101 115200
```

実機での出力例は `INFO - SHT40: 24.80 C, 45.94 %RH` です。

書き込み時に接続できない場合は、USB接続した状態でAtomS3のリセットボタンを緑色のLEDが点灯するまで長押しして離し、ダウンロードモードにしてから再実行します。 [AtomS3のダウンロードモード](https://docs.m5stack.com/en/core/AtomS3#download-mode)

## 書き込み用のバイナリ

ブートローダー、パーティションテーブル、アプリを含む単一の `.bin` を生成できます。対応する書き込み開始アドレスは `0x0` です。

```sh
espflash save-image --chip esp32s3 --flash-size 8mb --merge --skip-padding \
  target/xtensa-esp32s3-none-elf/release/atom_poc target/atom_poc-esp32s3.bin
```

## eduroamとTailscale

> eduroamへの接続は、所属機関・接続先の規程で認められた範囲での一時的な動作テスト用です。常設・常時接続の用途は想定していません。

AtomS3はWi-Fiを経由して `atoms3-env` としてtailnetに参加します。温湿度表示と非同期処理はどちらのネットワーク版もEmbassyです。Tailscale通信にはMITライセンスの [arkitekt-mesh-embassy](https://github.com/arkitektio/arkitekt-mesh) を使っています。

| 用途 | feature | ビルド |
| --- | --- | --- |
| 温湿度のみ | なし | `cargo build --release --locked` |
| 通常の2.4 GHz Wi-FiとTailscale | `tailscale` | `cargo build --release --locked --features tailscale` |
| eduroamとTailscale | `eduroam` | `cargo eduroam-build --locked` |

通常のWi-Fi版はesp-radioを使用します。eduroam版はESP-IDFでRADIUSサーバー名を照合し、Tailscaleの制御サーバーとDERPへのTLS接続にはESP-TLSを使用します。

### 1. `.env` に所属機関の設定を書く

`.env` がなければ `.env.example` をコピーします。大学のeduroam案内や [eduroam CAT](https://cat.eduroam.org/) の所属機関プロファイルに従ってください。AtomS3は2.4 GHzのWi-Fiを使用します。

| 項目 | 入力するもの |
| --- | --- |
| `DEVICE_NAME` | 装置名。半角英小文字、数字、途中のハイフンで1〜63文字。省略すると `atoms3-env` |
| `WIFI_SSID` | `eduroam` |
| `WIFI_EAP_METHOD` | `PEAP` または `TTLS` |
| `WIFI_PHASE2` | `MSCHAPV2` または `PAP`。`PEAP` のときは `MSCHAPV2` |
| `WIFI_USERNAME` | 所属機関指定のeduroam ID。`@` 以降も含める |
| `WIFI_PASSWORD` | eduroam用のパスワード |
| `WIFI_ANONYMOUS_IDENTITY` | 指定された外部ID。指定がなければ空欄 |
| `WIFI_SERVER_NAME` | 所属機関指定のRADIUSサーバー名を1つ |
| `WIFI_CA_CERT` | 所属機関指定のCA証明書ファイル（PEMまたはDER） |

`.env` と `.wifi/` はGitの対象外です。`.env` はUSB設定ツールが読み取り、パスワードはファームウェアのバイナリやシリアルログに入りません。eduroamの設定はRAMに保持するため、電源を入れ直したらUSBから再送します。その際、Macの時刻も渡し、RADIUSサーバー証明書の有効期間を検証します。Tailscaleのノード鍵は `atom-config` パーティションに保存するため、毎回のログインは不要です。

### 2. eduroam対応のファームウェアを書き込む

初回は `cargo +stable install ldproxy --locked` でESP-IDF用のリンカープロキシをインストールします。`cargo eduroam-build` の初回実行時にESP-IDFのSDKと必要なビルドツールが取得されます。

```sh
source "$HOME/export-esp.sh"
cargo eduroam-build --locked
bootloader=$(find target/xtensa-esp32s3-espidf/release/build \
  -path '*/out/build/bootloader/bootloader.bin' -print -quit)
espflash flash --chip esp32s3 --flash-size 8mb --before usb-reset \
  --bootloader "$bootloader" --partition-table partitions.csv \
  target/xtensa-esp32s3-espidf/release/atom_poc_eduroam
```

### 3. USBで設定を送り、ブラウザで参加を承認する

シリアルモニターを閉じてから、`espflash list-ports` に表示されたポートを指定します。設定ツールは `.env` を読み取り、USB接続を開いたまま進行状況を表示します。`TAILNET_LOGIN` にURLが表示されたら、ブラウザで開いてtailnetへの参加を承認します。参加できると `TAILNET_JOINED` と割り当てIPが表示されます。

```sh
uv run tools/provision_wifi.py /dev/cu.usbmodem1101 --monitor
```

参加後もUSBログを表示するには `--keep-open` を指定します。Macから `tailscale ping <TAILNET_JOINEDに表示されたIPv4アドレス>` を実行すると、端末間の通信を確認できます。

通常のWi-Fi版では、`cargo build --release --locked --features tailscale` の成果物 `target/xtensa-esp32s3-none-elf/release/atom_poc` を `partitions.csv` 付きで書き込み、設定ツールに `--personal --monitor` を指定します。

### 4. Tailscale経由で温湿度を取得する

eduroam版は装置名と温湿度を表示する [dashboard.html](dashboard.html) を内蔵しています。MacまたはスマホのTailscaleをAtomS3と同じtailnetに接続し、[接続ページ](https://ks250206.github.io/atom_poc/) に `TAILNET_JOINED` に表示されたIPv4アドレスを入力します。ブラウザで `http://<AtomS3のTailscale IPv4>:8080/` を直接開くこともできます。スマホはWi-Fiでもモバイル回線でも接続できます。

GitHub Pagesは接続ページのHTMLを配信します。ブラウザは温湿度の表示ページとデータをAtomS3からTailscale経由で取得します。

JSONで取得するときは、`ATOM_TAILNET_IP` にAtomS3のIPv4アドレスを設定し、`/reading` を指定します。

```sh
curl -fsS --max-time 10 "http://${ATOM_TAILNET_IP}:8080/reading"
```

`device_name`、`temperature_c`（℃）、`humidity_rh`（相対湿度 %）を返します。最新の測定に失敗したときは HTTP 503 を返します。装置名を変えるときは `.env` の `DEVICE_NAME` を編集し、AtomS3を再起動してUSBから設定を再送します。
