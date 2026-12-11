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


def personal_command(gui):
    ssid = ask("2.4 GHz Wi-Fiのネットワーク名（SSID）", gui=gui).encode()
    password = ask("Wi-Fiのパスワード（入力内容は表示されません）", hidden=True, gui=gui).encode()
    if not 1 <= len(ssid) <= 32 or len(password) not in {0, *range(8, 64)}:
        raise SystemExit("SSIDは1〜32バイト、パスワードは8〜63バイトです。オープンWi-Fiは空欄にします。")
    return f"WIFI {ssid.hex()} {password.hex()}\n".encode("ascii")


def enterprise_command(env_file):
    settings = dotenv_values(env_file, interpolate=False)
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
        raise SystemExit(".env に入力が必要です → " + ", ".join(missing))
    profile = {name: (settings.get(key) or "") for name, key in fields.items()}
    device_name = settings.get("DEVICE_NAME") or "atoms3-env"
    if not re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", device_name):
        raise SystemExit("DEVICE_NAMEは半角英小文字・数字・ハイフンで1〜63文字にします。")
    profile["device_name"] = device_name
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
    mode.add_argument("--env-file", type=Path, default=Path(".env"), help="eduroam settings file")
    mode.add_argument("--personal", action="store_true", help="prompt for WPA2 Personal instead")
    mode.add_argument("--gui", action="store_true", help="prompt for WPA2 Personal using macOS dialogs")
    parser.add_argument("--monitor", action="store_true", help="keep the USB session open until Tailscale joins")
    parser.add_argument("--keep-open", action="store_true", help="continue monitoring after Tailscale joins")
    args = parser.parse_args()
    if args.personal or args.gui:
        command = personal_command(args.gui)
    else:
        command = enterprise_command(args.env_file)
    try:
        configure(args.port, command, args.monitor or args.keep_open, args.keep_open)
    except KeyboardInterrupt:
        pass
