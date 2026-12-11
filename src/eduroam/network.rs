use embassy_futures::select::{Either, select};
use embassy_time::Timer;
use esp_idf_svc::{
    eventloop::EspSystemEventLoop,
    hal::modem::Modem,
    nvs::{EspDefaultNvs, EspDefaultNvsPartition},
    sys::{self, EspError},
    timer::EspTaskTimerService,
    wifi::{AsyncWifi, AuthMethod, ClientConfiguration, Configuration, EspWifi},
};
use mesh_embassy::{
    Config, Mesh, MeshError,
    mesh_core::{
        self,
        control::session::{Refusal, SessionError},
        keys::PrivateKey,
    },
};
use std::ffi::CString;

use crate::{
    enterprise_settings::EnterpriseSettings,
    readings,
    transport::{NetDial, NetworkUdp},
};

type Failure = Box<dyn std::error::Error>;

#[embassy_executor::task]
pub async fn run(modem: Modem<'static>) {
    if let Err(error) = run_network(modem).await {
        log::error!("EDUROAM_SETUP_ERROR {error}");
    }
}

async fn run_network(modem: Modem<'static>) -> Result<(), Failure> {
    let sysloop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;
    let store = EspDefaultNvs::new(nvs, "atoms3-ts", true)?;
    let timer = EspTaskTimerService::new()?;
    // Pass no Wi-Fi NVS store: university login credentials live in RAM.
    let wifi = EspWifi::new(modem, sysloop.clone(), None)?;
    let mut wifi = AsyncWifi::wrap(wifi, sysloop, timer)?;
    let profile = receive_profile().await?;
    let device_name = profile.device_name.as_deref().unwrap_or("atoms3-env");
    if !(1..=63).contains(&device_name.len())
        || device_name.starts_with('-')
        || device_name.ends_with('-')
        || !device_name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err("invalid DEVICE_NAME".into());
    }
    let device_name = device_name.to_owned();
    wifi.set_configuration(&Configuration::Client(ClientConfiguration {
        ssid: profile
            .ssid
            .as_str()
            .try_into()
            .map_err(|_| "invalid Wi-Fi SSID")?,
        auth_method: AuthMethod::WPA2Enterprise,
        ..Default::default()
    }))?;
    // Apply RADIUS name and CA before enabling enterprise auth or connecting.
    let _certificate = configure_eap(profile)?;
    wifi.start().await?;
    wifi.connect().await?;
    log::info!("WIFI_CONNECTED");
    wifi.wait_netif_up().await?;
    log::info!("WIFI_DHCP_READY");

    mesh_core::random::set_source(random_bytes);
    mesh_core::time::set_wall_clock(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
    });
    let mut config = Config::small(
        "https://controlplane.tailscale.com".into(),
        key(&store, "machine")?,
        key(&store, "node")?,
    );
    config.hostname = device_name;
    config.settings.tcp_buffer = 4096;
    config.settings.listen_buffer = 1536;
    config.settings.max_active_peers = 4;
    config.derp_queue = 8;
    config.http2.header_table_size = 1024;
    let mesh = Mesh::new(config.clone());
    let dial = NetDial;
    let mut last_login = None;
    loop {
        let local = wifi.wifi().sta_netif().get_ip_info()?.ip;
        let udp = NetworkUdp::bind(local)?;
        let joined = async {
            mesh.joined().await;
            log::info!("TAILNET_JOINED {:?}", mesh.addresses());
            readings::serve(&mesh, &config.hostname).await;
        };
        let wifi_lost = wifi.wifi_wait(|wifi| wifi.is_connected(), None);
        match select(select(mesh.run(&udp, &dial), joined), wifi_lost).await {
            Either::First(Either::First(result)) => match result {
                Err(MeshError::Control(SessionError::Refused(Refusal::NeedsLogin(Some(url))))) => {
                    if last_login.as_ref() != Some(&url) {
                        log::info!("TAILNET_LOGIN {url}");
                        last_login = Some(url);
                    }
                }
                Err(error) => log::warn!("Tailnet retry: {error}"),
                Ok(()) => return Ok(()),
            },
            Either::Second(result) => {
                result?;
                log::warn!("eduroam disconnected");
                while let Err(error) = wifi.connect().await {
                    log::warn!("eduroam reconnect: {error}");
                    Timer::after_secs(5).await;
                }
                wifi.wait_netif_up().await?;
            }
            _ => return Ok(()),
        }
        drop(udp);
        Timer::after_secs(8).await;
        mesh.restart(config.clone());
    }
}

async fn receive_profile() -> Result<EnterpriseSettings, Failure> {
    let mut driver = sys::usb_serial_jtag_driver_config_t {
        tx_buffer_size: 2048,
        rx_buffer_size: 8192,
    };
    unsafe {
        check(sys::usb_serial_jtag_driver_install(&mut driver))?;
        sys::esp_vfs_usb_serial_jtag_use_driver();
    }
    log::info!("WIFI_SETUP_READY");
    let mut line = Vec::new();
    let mut overflow = false;
    loop {
        let mut bytes = [0; 128];
        // Only this task reads from the USB driver. A zero timeout keeps Embassy running.
        let count = unsafe {
            sys::usb_serial_jtag_read_bytes(bytes.as_mut_ptr().cast(), bytes.len() as _, 0)
        };
        if count < 0 {
            return Err("USB configuration read failed".into());
        }
        for &byte in &bytes[..count as usize] {
            match byte {
                b'\n' => {
                    if !overflow && let Some(json) = line.strip_prefix(b"EAP ") {
                        let settings =
                            serde_json::from_slice(json).map_err(|_| "invalid EAP profile")?;
                        log::info!("WIFI_SETTINGS_RECEIVED");
                        return Ok(settings);
                    }
                    line.clear();
                    overflow = false;
                }
                b'\r' => {}
                byte if line.len() < 6200 => line.push(byte),
                _ => overflow = true,
            }
        }
        Timer::after_millis(2).await;
    }
}

fn configure_eap(settings: EnterpriseSettings) -> Result<CString, Failure> {
    let (method, phase) = match (settings.method.as_str(), settings.phase2.as_str()) {
        ("PEAP", "MSCHAPV2") => (sys::esp_eap_method_t_ESP_EAP_TYPE_PEAP, None),
        ("TTLS", "PAP") => (
            sys::esp_eap_method_t_ESP_EAP_TYPE_TTLS,
            Some(sys::esp_eap_ttls_phase2_types_ESP_EAP_TTLS_PHASE2_PAP),
        ),
        ("TTLS", "MSCHAPV2") => (
            sys::esp_eap_method_t_ESP_EAP_TYPE_TTLS,
            Some(sys::esp_eap_ttls_phase2_types_ESP_EAP_TTLS_PHASE2_MSCHAPV2),
        ),
        _ => return Err("unsupported EAP method or phase 2".into()),
    };
    if !settings.server_name.contains('.')
        || settings.server_name.len() > 253
        || !settings
            .server_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return Err("expected RADIUS DNS name is required".into());
    }
    if !settings.ca_pem.starts_with("-----BEGIN CERTIFICATE-----\n")
        || settings.ca_pem.len() > 5000
        || !(1_735_689_600..4_102_444_800).contains(&settings.unix_seconds)
    {
        return Err("CA certificate and valid UTC time are required".into());
    }
    if settings.username.is_empty()
        || settings.username.len() > 128
        || settings.username.contains('\0')
        || settings.password.is_empty()
        || settings.password.len() > 64
        || settings.password.contains('\0')
        || settings.anonymous_identity.len() > 128
        || settings.anonymous_identity.contains('\0')
    {
        return Err("invalid EAP identity or password fields".into());
    }
    let domain = CString::new(settings.server_name)?;
    let certificate = CString::new(settings.ca_pem)?;
    let identity = if settings.anonymous_identity.is_empty() {
        &settings.username
    } else {
        &settings.anonymous_identity
    };
    let clock = sys::timeval {
        tv_sec: settings.unix_seconds as _,
        tv_usec: 0,
    };
    unsafe {
        if sys::settimeofday(&clock, std::ptr::null()) != 0 {
            return Err("setting UTC for EAP certificate validation failed".into());
        }
        check(sys::esp_eap_client_set_domain_name(domain.as_ptr()))?;
        check(sys::esp_eap_client_set_ca_cert(
            certificate.as_bytes_with_nul().as_ptr(),
            certificate.as_bytes_with_nul().len() as _,
        ))?;
        check(sys::esp_eap_client_set_disable_time_check(false))?;
        check(sys::esp_eap_client_set_eap_methods(method))?;
        if let Some(phase) = phase {
            check(sys::esp_eap_client_set_ttls_phase2_method(phase))?;
        }
        check(sys::esp_eap_client_set_identity(
            identity.as_ptr(),
            identity.len() as _,
        ))?;
        check(sys::esp_eap_client_set_username(
            settings.username.as_ptr(),
            settings.username.len() as _,
        ))?;
        check(sys::esp_eap_client_set_password(
            settings.password.as_ptr(),
            settings.password.len() as _,
        ))?;
        check(sys::esp_wifi_sta_enterprise_enable())?;
    }
    log::info!("EDUROAM_SERVER_VALIDATION_CONFIGURED");
    Ok(certificate)
}

fn check(code: i32) -> Result<(), EspError> {
    EspError::convert(code)
}

fn key(store: &EspDefaultNvs, name: &str) -> Result<PrivateKey, Failure> {
    let mut bytes = [0; 32];
    if let Some(value) = store.get_blob(name, &mut bytes)? {
        return Ok(PrivateKey::from_bytes(value.try_into()?));
    }
    let key = PrivateKey::generate();
    store.set_blob(name, key.as_bytes())?;
    Ok(key)
}

fn random_bytes(bytes: &mut [u8]) {
    // This source is used once the RF entropy source is active.
    unsafe { sys::esp_fill_random(bytes.as_mut_ptr().cast(), bytes.len()) };
}
