# eduroam接続の一時テスト

所属機関と接続先の規程で認められた範囲で、一時的な動作確認に使うオプションです。常設・常時接続は想定していません。通常のWi-Fiでのセットアップは [README](../README.md) を参照してください。

## 設定

[.env.eduroam.example](../.env.eduroam.example) を `.env.eduroam` にコピーし、所属機関の案内や [eduroam CAT](https://cat.eduroam.org/) のプロファイルに従って設定します。

| 項目 | 入力するもの |
| --- | --- |
| `WIFI_SSID` | `eduroam` |
| `WIFI_EAP_METHOD` | `PEAP` または `TTLS` |
| `WIFI_PHASE2` | `MSCHAPV2` または `PAP`。`PEAP` のときは `MSCHAPV2` |
| `WIFI_USERNAME` | 所属機関指定のeduroam ID。`@` 以降も含める |
| `WIFI_PASSWORD` | eduroam用のパスワード |
| `WIFI_ANONYMOUS_IDENTITY` | 指定された外部ID。指定がなければ空欄 |
| `WIFI_SERVER_NAME` | 所属機関指定のRADIUSサーバー名を1つ |
| `WIFI_CA_CERT` | 所属機関指定のCA証明書ファイル（PEMまたはDER）。相対パスは設定ファイルの場所が基準 |
| `DEVICE_NAME` | 装置名。省略すると `atoms3-env` |

`.env.eduroam` と `.wifi/` はGitの対象外です。eduroamの設定はAtomS3のRAMに保持するため、電源を入れ直すたびにUSBから送り直します。設定ツールはMacの時刻も送り、ESP-IDFがRADIUSサーバー名、CA証明書、有効期間を照合します。Tailscaleの鍵はNVSに保存します。

## ビルドと書き込み

初回は `cargo +stable install ldproxy --locked` でESP-IDF用のリンカープロキシをインストールします。初回ビルド時にESP-IDFのSDKと必要なツールを取得します。

```sh
source "$HOME/export-esp.sh"
cargo eduroam-build --locked
bootloader=$(find target/xtensa-esp32s3-espidf/release/build \
  -path '*/out/build/bootloader/bootloader.bin' -print -quit)
espflash flash --chip esp32s3 --flash-size 8mb --before usb-reset \
  --bootloader "$bootloader" --partition-table partitions.csv \
  target/xtensa-esp32s3-espidf/release/atom_poc_eduroam
```

## USBで設定を送る

シリアルモニターを閉じ、実機のポートを指定します。

```sh
uv run tools/provision_wifi.py /dev/cu.usbmodem1101 --eduroam --monitor
```

以前のeduroam用 `.env` をそのまま使う場合は、上のコマンドに `--env-file .env` を追加します。参加承認とダッシュボードの開き方は [README](../README.md#3-macやスマホから温湿度を見る) と同じです。
