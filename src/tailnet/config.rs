use embassy_time::Timer;
use esp_bootloader_esp_idf::partitions::{
    AutoFlashRegion, Error, FlashStorage, PARTITION_TABLE_MAX_LEN, read_partition_table,
};
use esp_hal::{Blocking, usb::usb_serial_jtag::UsbSerialJtagRx};
use heapless::String;
use mesh_embassy::mesh_core::keys::PrivateKey;

use super::enterprise::EnterpriseSettings;

const SECTOR: u32 = 4096;
const KEY_OFFSET: u32 = SECTOR;
const WIFI_MAGIC: &[u8; 4] = b"AWF1";
const KEY_MAGIC: &[u8; 4] = b"ATN1";

pub struct WifiSettings {
    pub ssid: String<32>,
    pub password: String<64>,
}

pub enum WifiProfile {
    Personal(WifiSettings),
    Enterprise(EnterpriseSettings),
}

pub struct ConfigStore<'a>(AutoFlashRegion<'a, 'static>);

impl<'a> ConfigStore<'a> {
    pub fn open(flash: &'a mut FlashStorage<'static>) -> Result<Self, Error> {
        let mut buffer = [0; PARTITION_TABLE_MAX_LEN];
        let table = read_partition_table(flash, &mut buffer)?;
        let entry = table
            .iter()
            .find(|entry| {
                entry.label_as_str() == "atom-config"
                    && entry.raw_type() == 1
                    && entry.raw_subtype() == 0x06
                    && entry.len() == 2 * SECTOR
            })
            .ok_or(Error::Invalid)?;
        Ok(Self(entry.as_auto_flash_region(flash)))
    }

    pub fn wifi(&mut self) -> Result<Option<WifiSettings>, Error> {
        let mut data = [0; 108];
        self.0.read(0, &mut data)?;
        if !valid(&data, WIFI_MAGIC) {
            return Ok(None);
        }
        Ok(parse_wifi(data[4], data[5], &data[8..104]))
    }

    pub fn save_wifi(&mut self, wifi: &WifiSettings) -> Result<(), Error> {
        let mut data = [0; 108];
        data[..4].copy_from_slice(WIFI_MAGIC);
        data[4] = wifi.ssid.len() as u8;
        data[5] = wifi.password.len() as u8;
        let end = 8 + wifi.ssid.len();
        data[8..end].copy_from_slice(wifi.ssid.as_bytes());
        data[end..end + wifi.password.len()].copy_from_slice(wifi.password.as_bytes());
        self.save(0, &mut data)
    }

    pub fn keys(&mut self) -> Result<(PrivateKey, PrivateKey), Error> {
        let mut data = [0; 72];
        self.0.read(KEY_OFFSET, &mut data)?;
        if valid(&data, KEY_MAGIC) {
            let machine = PrivateKey::from_bytes(data[4..36].try_into().unwrap());
            let node = PrivateKey::from_bytes(data[36..68].try_into().unwrap());
            return Ok((machine, node));
        }

        let machine = PrivateKey::generate();
        let node = PrivateKey::generate();
        data[..4].copy_from_slice(KEY_MAGIC);
        data[4..36].copy_from_slice(machine.as_bytes());
        data[36..68].copy_from_slice(node.as_bytes());
        self.save(KEY_OFFSET, &mut data)?;
        Ok((machine, node))
    }

    fn save(&mut self, offset: u32, data: &mut [u8]) -> Result<(), Error> {
        let end = data.len() - 4;
        let crc = crc32fast::hash(&data[..end]);
        data[end..].copy_from_slice(&crc.to_le_bytes());
        self.0.erase(offset, offset + SECTOR)?;
        self.0.write(offset, data)
    }
}

fn valid(data: &[u8], magic: &[u8; 4]) -> bool {
    let (payload, crc) = data.split_at(data.len() - 4);
    payload.starts_with(magic) && crc == crc32fast::hash(payload).to_le_bytes()
}

fn parse_wifi(ssid: u8, password: u8, data: &[u8]) -> Option<WifiSettings> {
    let ssid = usize::from(ssid);
    let password = usize::from(password);
    if !(1..=32).contains(&ssid) || !(password == 0 || (8..=63).contains(&password)) {
        return None;
    }
    let ssid_text = core::str::from_utf8(data.get(..ssid)?).ok()?;
    let password_text = core::str::from_utf8(data.get(ssid..ssid + password)?).ok()?;
    if ssid_text.contains('\0') || password_text.contains('\0') {
        return None;
    }
    Some(WifiSettings {
        ssid: String::try_from(ssid_text).ok()?,
        password: String::try_from(password_text).ok()?,
    })
}

/// One line from the local USB setup tool: SSID and password in hex. The
/// hardware serial RX does not echo the input.
pub async fn receive_wifi(rx: &mut UsbSerialJtagRx<'_, Blocking>) -> WifiProfile {
    let mut line = alloc::vec::Vec::new();
    let mut overflow = false;
    loop {
        let mut chunk = [0; 64];
        let count = rx.read_buffered(&mut chunk).unwrap_or(0);
        for &byte in &chunk[..count] {
            match byte {
                b'\n' => {
                    if !overflow {
                        if let Some(settings) = decode_line(&line) {
                            return WifiProfile::Personal(settings);
                        }
                        if let Some(json) = line.strip_prefix(b"EAP ") {
                            match serde_json::from_slice(json) {
                                Ok(settings) => return WifiProfile::Enterprise(settings),
                                Err(_) => log::warn!("Invalid eduroam profile"),
                            }
                        }
                    }
                    line.clear();
                    overflow = false;
                }
                b'\r' => {}
                byte if line.len() < 6200 => line.push(byte),
                _ => overflow = true,
            }
        }
        Timer::after_millis(1).await;
    }
}

fn decode_line(line: &[u8]) -> Option<WifiSettings> {
    let text = core::str::from_utf8(line).ok()?.strip_prefix("WIFI ")?;
    let (ssid, password) = text.split_once(' ')?;
    if ssid.len() % 2 != 0 || password.len() % 2 != 0 || ssid.len() > 64 || password.len() > 126 {
        return None;
    }
    let mut data = [0; 96];
    let ssid = ssid.as_bytes().chunks_exact(2);
    let password = password.as_bytes().chunks_exact(2);
    let sizes = (ssid.len() as u8, password.len() as u8);
    for (dst, pair) in data.iter_mut().zip(ssid.chain(password)) {
        *dst = (char::from(pair[0]).to_digit(16)? as u8) << 4
            | char::from(pair[1]).to_digit(16)? as u8;
    }
    parse_wifi(sizes.0, sizes.1, &data)
}
