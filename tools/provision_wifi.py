# /// script
# requires-python = ">=3.10"
# dependencies = ["pyserial>=3.5,<4", "python-dotenv>=1,<2"]
# ///

"""Send Wi-Fi settings over the AtomS3's local USB serial connection."""

import argparse
import getpass
import json
from pathlib import Path
import re
import ssl
import subprocess
import time

import serial
from dotenv import dotenv_values


def ask(prompt, *, hidden=False, gui=False):
    if not gui:
        return getpass.getpass(prompt + ": ") if hidden else input(prompt + ": ")
    script = """on run argv
        if item 2 of argv is "hidden" then
            set reply to display dialog (item 1 of argv) default answer "" with hidden answer with title "AtomS3 Wi-Fi"
        else
            set reply to display dialog (item 1 of argv) default answer "" with title "AtomS3 Wi-Fi"
        end if
        return text returned of reply
    end run"""
    response = subprocess.run(
        ["osascript", "-e", script, prompt, "hidden" if hidden else "visible"],
        capture_output=True,
        text=True,
        check=False,
    )
    if response.returncode:
        raise SystemExit("Wi-Fi setup canceled")
    return response.stdout.removesuffix("\n")


def load_settings(path):
    if not path.is_file():
        raise SystemExit(f"設定ファイル {path} がありません。対応する .example をコピーしてください。")
    return dotenv_values(path, interpolate=False)


def device_name(settings):
    name = settings.get("DEVICE_NAME") or "atoms3-env"
    if not re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", name):
        raise SystemExit("DEVICE_NAMEは半角英小文字・数字・ハイフンで1〜63文字にします。")
    return name


def personal_command(settings):
    if settings.get("WIFI_EAP_METHOD") or settings.get("WIFI_USERNAME"):
        raise SystemExit("このファイルはeduroam用です。一時テストでは --eduroam を指定してください。")
    ssid = (settings.get("WIFI_SSID") or "").encode()
    password = (settings.get("WIFI_PASSWORD") or "").encode()
    if not 1 <= len(ssid) <= 32 or b"\0" in ssid:
        raise SystemExit("WIFI_SSIDは1〜32バイトで入力してください。")
    if len(password) not in {0, *range(8, 64)} or b"\0" in password:
        raise SystemExit("WIFI_PASSWORDは8〜63バイトです。パスワードのないWi-Fiでは空欄にします。")
    return f"WIFI {ssid.hex()} {password.hex()} {device_name(settings)}\n".encode("ascii")


def prompt_personal(gui):
    return personal_command({
        "WIFI_SSID": ask("2.4 GHz Wi-Fiのネットワーク名（SSID）", gui=gui),
        "WIFI_PASSWORD": ask("Wi-Fiのパスワード（入力内容は表示されません）", hidden=True, gui=gui),
        "DEVICE_NAME": ask("装置名（空欄で atoms3-env）", gui=gui),
    })


def enterprise_command(env_file):
    settings = load_settings(env_file)
    fields = {
        "ssid": "WIFI_SSID",
        "username": "WIFI_USERNAME",
        "password": "WIFI_PASSWORD",
        "anonymous_identity": "WIFI_ANONYMOUS_IDENTITY",
        "server_name": "WIFI_SERVER_NAME",
        "method": "WIFI_EAP_METHOD",
        "phase2": "WIFI_PHASE2",
    }
    missing = [key for key in [*fields.values(), "WIFI_CA_CERT"]
               if key != "WIFI_ANONYMOUS_IDENTITY" and not settings.get(key)]
    if missing:
        raise SystemExit("設定ファイルに入力が必要です → " + ", ".join(missing))
    profile = {name: (settings.get(key) or "") for name, key in fields.items()}
    profile["device_name"] = device_name(settings)
    for name in ("method", "phase2"):
        profile[name] = profile[name].upper().replace("-", "")
    if (profile["method"], profile["phase2"]) not in {("PEAP", "MSCHAPV2"), ("TTLS", "PAP"), ("TTLS", "MSCHAPV2")}:
        raise SystemExit("対応する認証方式は PEAP/MSCHAPV2、TTLS/PAP、TTLS/MSCHAPV2 です。")
    ca_path = env_file.parent / settings["WIFI_CA_CERT"]
    try:
        ca = ca_path.read_bytes()
        if ca.startswith(b"-----BEGIN CERTIFICATE-----"):
            pem = ca.decode("ascii").replace("\r\n", "\n")
        else:
            pem = ssl.DER_cert_to_PEM_cert(ca)
        ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT).load_verify_locations(cadata=pem)
    except (OSError, ValueError) as exc:
        raise SystemExit("大学指定のCA証明書をWIFI_CA_CERTに設定してください。") from exc
    profile.update(ca_pem=pem, unix_seconds=int(time.time()))
    command = ("EAP " + json.dumps(profile, ensure_ascii=False, separators=(",", ":")) + "\n").encode()
    if len(command) > 6200 or len(pem) > 5000:
        raise SystemExit("設定とCA証明書が大きすぎます。大学指定のCA証明書だけを入れてください。")
    return command


def configure(port, command, monitor, keep_open):
    connection = serial.Serial(baudrate=115200, timeout=0.25, write_timeout=2)
    connection.port, connection.dtr, connection.rts = port, False, False
    with connection:
        deadline = time.monotonic() + 35
        next_send = 0
        acknowledged = False
        while time.monotonic() < deadline:
            if not acknowledged and time.monotonic() >= next_send:
                connection.write(command)
                next_send = time.monotonic() + 4
            line = connection.readline().decode(errors="replace").strip()
            if "WIFI_SETTINGS_RECEIVED" in line:
                acknowledged = True
            if "EDUROAM_SERVER_VALIDATION_CONFIGURED" in line:
                print("RADIUSサーバー名とCA証明書の照合を設定しました", flush=True)
            if "WIFI_CONNECTED" in line:
                print("AtomS3 joined Wi-Fi", flush=True)
                if monitor:
                    print("Tailscaleのログを待っています（終了は Ctrl+C）", flush=True)
                    while True:
                        status = connection.readline().decode(errors="replace").strip()
                        if any(marker in status for marker in ("TAILNET_", "Tailnet", "SNTP", "WIFI_DHCP_READY", "WIFI_SETUP_READY", "EDUROAM_SETUP_ERROR", "Guru Meditation", "assert failed", "panicked", "abort()", "allocation", "Backtrace:")):
                            print(status, flush=True)
                        if "TAILNET_JOINED" in status and not keep_open:
                            return
                        if "EDUROAM_SETUP_ERROR" in status:
                            raise SystemExit(1)
                return
            if "Tailnet configuration partition:" in line or "EDUROAM_SETUP_ERROR" in line:
                raise SystemExit(line)
        raise SystemExit("AtomS3 did not report a Wi-Fi connection. Check the SSID, password and USB port.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("port", help="USB serial port, for example /dev/cu.usbmodem1101")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--eduroam", action="store_true", help="use the optional eduroam firmware and profile")
    mode.add_argument("--personal", action="store_true", help="prompt for ordinary Wi-Fi settings in the terminal")
    mode.add_argument("--gui", action="store_true", help="prompt for WPA2 Personal using macOS dialogs")
    parser.add_argument("--env-file", type=Path, help="settings file (default: .env or .env.eduroam with --eduroam)")
    parser.add_argument("--monitor", action="store_true", help="keep the USB session open until Tailscale joins")
    parser.add_argument("--keep-open", action="store_true", help="continue monitoring after Tailscale joins")
    args = parser.parse_args()
    if args.eduroam:
        command = enterprise_command(args.env_file or Path(".env.eduroam"))
    elif args.personal or args.gui:
        if args.env_file:
            parser.error("--env-file cannot be combined with an interactive mode")
        command = prompt_personal(args.gui)
    else:
        command = personal_command(load_settings(args.env_file or Path(".env")))
    try:
        configure(args.port, command, args.monitor or args.keep_open, args.keep_open)
    except KeyboardInterrupt:
        pass
