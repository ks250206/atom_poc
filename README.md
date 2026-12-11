# AtomS3 + ENV IV

M5Stack AtomS3（C123）とENV IV（U001-D）用のRust Embassyファームウェアです。SHT40で温度と相対湿度を1秒ごとに測り、内蔵LCDとUSBシリアルに表示します。標準構成は2.4 GHzのWi-FiでTailscaleに接続し、AtomS3自身が温湿度のHTMLとJSONを配信します。

## 接続

ENV IVを付属のGroveケーブルでAtomS3の側面に接続し、AtomS3をデータ通信対応のUSB-CケーブルでMacにつなぎます。

| Grove | AtomS3 | ENV IV |
| --- | --- | --- |
| 黒 | GND | GND |
| 赤 | 5 V | 5 V |
| 黄 | GPIO2 | SDA |
| 白 | GPIO1 | SCL |

[AtomS3のピン配置](https://docs.m5stack.com/en/core/AtomS3) · [ENV IVのピン配置](https://docs.m5stack.com/en/unit/Unit_ENV-IV)

## 1. ファームウェアを書き込む

macOSでは、`rustup` とHomebrewがある環境で次のようにセットアップします。[Espressifのツールチェーン導入手順](https://docs.espressif.com/projects/rust/book/getting-started/toolchain.html)

```sh
cargo +stable install espup --locked
espup install --targets esp32s3 --toolchain-version 1.100.0.0
brew install espflash
```

標準のWi-Fi版をビルドし、`partitions.csv` を指定して書き込みます。ESP機器が複数ある場合は、`espflash list-ports` でAtomS3のポートを確認し、`espflash flash` に `--port` を指定します。

```sh
source "$HOME/export-esp.sh"
cargo build --release --locked
espflash flash --chip esp32s3 --flash-size 8mb --before usb-reset \
  --partition-table partitions.csv target/xtensa-esp32s3-none-elf/release/atom_poc
```

`cargo run --release --locked` でも書き込めます。シリアルモニターは `Ctrl+C` で終了します。書き込めない場合はAtomS3をダウンロードモードにしてから再実行します。[ダウンロードモードの手順](https://docs.m5stack.com/en/core/AtomS3#download-mode)

## 2. Wi-Fiと装置名を設定する

`.env.example` を `.env` にコピーし、2.4 GHzのWi-FiのSSIDとWPA2 Personalのパスワードを入力します。パスワードのないWi-Fiでは `WIFI_PASSWORD` を空欄にします。

| 項目 | 入力するもの |
| --- | --- |
| `WIFI_SSID` | 接続するWi-FiのSSID |
| `WIFI_PASSWORD` | Wi-Fiのパスワード |
| `DEVICE_NAME` | 装置名。半角英小文字、数字、途中のハイフンで1〜63文字。省略すると `atoms3-env` |

シリアルモニターを閉じ、実機のポートを指定して設定を送ります。このコマンドには `uv` が必要です。

```sh
uv run tools/provision_wifi.py /dev/cu.usbmodem1101 --monitor
```

端末から対話入力する場合は `--personal`、macOSのダイアログで入力する場合は `--gui` を指定します。通常のWi-Fi設定と装置名は接続に成功した時点でAtomS3のフラッシュに保存され、再起動時にも使われます。設定を変更するときは、設定ツールを起動して送信待ちになってからAtomS3を再起動します。`.env` はGitの対象外です。

初回は、`TAILNET_LOGIN` に表示されたURLをブラウザで開き、tailnetへの参加を承認します。参加後は `TAILNET_JOINED` に装置のIPが表示されます。Tailscaleの鍵はAtomS3に保存されます。

## 3. Macやスマホから温湿度を見る

MacまたはスマホのTailscaleをAtomS3と同じtailnetにつなぎ、[接続ページ](https://ks250206.github.io/atom_poc/)で `TAILNET_JOINED` に表示されたIPv4アドレスを入力します。スマホはWi-Fiでもモバイル回線でも接続できます。

AtomS3自身が [dashboard.html](dashboard.html) をポート `8080` の `/` で配信します。ブラウザで `http://<AtomS3のTailscale IPv4>:8080/` を直接開くと、装置名と温湿度を表示できます。GitHub Pagesは接続画面を配信し、ブラウザは測定値をAtomS3から取得します。

JSONを読む場合は、`ATOM_TAILNET_IP` にAtomS3のIPv4アドレスを設定してから実行します。測定に失敗したときはHTTP 503を返します。

```sh
curl -fsS --max-time 10 "http://${ATOM_TAILNET_IP}:8080/reading"
```

## ビルド構成

| 用途 | ビルド |
| --- | --- |
| 通常のWi-Fi、Tailscale、温湿度ダッシュボード | `cargo build --release --locked` |
| LCDとUSBシリアルで温湿度を表示 | `cargo build --release --locked --no-default-features` |
| [eduroam接続の一時テスト](docs/eduroam.md) | `cargo eduroam-build --locked` |

eduroam接続は、所属機関・接続先の規程で認められた範囲での一時テスト用です。常設・常時接続は想定していません。

ブートローダー、パーティションテーブル、アプリをまとめた `.bin` が必要な場合は次のように生成します。書き込み開始アドレスは `0x0` です。

```sh
espflash save-image --chip esp32s3 --flash-size 8mb --merge --skip-padding \
  --partition-table partitions.csv \
  target/xtensa-esp32s3-none-elf/release/atom_poc target/atom_poc-esp32s3.bin
```

## ライセンス

[MIT](LICENSE)。Tailscale通信には [arkitekt-mesh-embassy](https://github.com/arkitektio/arkitekt-mesh) を使用しています。
