pub use crate::enterprise_settings::EnterpriseSettings;
use alloc::{boxed::Box, ffi::CString};
use embassy_time::Instant;
use esp_radio::wifi::{
    Config, WifiController,
    sta::eap::{EapStationConfig, TtlsPhase2Method},
};
use esp_wifi_sys_esp32s3::include::{
    esp_eap_client_set_domain_name, esp_eap_client_set_eap_methods,
    esp_eap_method_t_ESP_EAP_TYPE_PEAP, esp_eap_method_t_ESP_EAP_TYPE_TTLS, timeval,
};
use portable_atomic::{AtomicU64, Ordering};

static CLOCK_BASE_US: AtomicU64 = AtomicU64::new(0);

impl EnterpriseSettings {
    pub fn configure(self, controller: &mut WifiController<'_>) -> Result<(), &'static str> {
        let (method, phase2) = match (self.method.as_str(), self.phase2.as_str()) {
            ("PEAP", "MSCHAPV2") => (esp_eap_method_t_ESP_EAP_TYPE_PEAP, None),
            ("TTLS", "PAP") => (
                esp_eap_method_t_ESP_EAP_TYPE_TTLS,
                Some(TtlsPhase2Method::Pap),
            ),
            ("TTLS", "MSCHAPV2") => (
                esp_eap_method_t_ESP_EAP_TYPE_TTLS,
                Some(TtlsPhase2Method::Mschapv2),
            ),
            _ => return Err("unsupported EAP method or inner authentication"),
        };
        let domain = self.server_name.as_str();
        if !domain.contains('.')
            || domain.len() > 253
            || !domain
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        {
            return Err("provide the expected RADIUS server name");
        }
        if self.username.is_empty()
            || self.password.is_empty()
            || self.username.len() > 128
            || self.password.len() > 64
            || self.anonymous_identity.len() > 128
        {
            return Err("invalid EAP identity or password length");
        }
        if self.ca_pem.len() > 5000 || !self.ca_pem.starts_with("-----BEGIN CERTIFICATE-----\n") {
            return Err("provide the institution's CA certificate");
        }
        if !(1_735_689_600..4_102_444_800).contains(&self.unix_seconds) {
            return Err("invalid UTC time from USB setup");
        }
        let domain = CString::new(domain).map_err(|_| "invalid server name")?;
        CLOCK_BASE_US.store(
            self.unix_seconds * 1_000_000 - Instant::now().as_micros(),
            Ordering::Relaxed,
        );
        let ssid = self
            .ssid
            .as_str()
            .try_into()
            .map_err(|_| "invalid EAP SSID")?;
        let identity = if self.anonymous_identity.is_empty() {
            self.username.clone()
        } else {
            self.anonymous_identity
        };
        let ca = CString::new(self.ca_pem).map_err(|_| "invalid CA certificate")?;
        // The ESP driver keeps the CA buffer for the station's lifetime. This
        // configuration is applied once per boot, including on reconnection.
        let ca = Box::leak(ca.into_bytes_with_nul().into_boxed_slice());
        let mut config = EapStationConfig::default()
            .with_ssid(ssid)
            .with_identity(identity)
            .with_username(self.username)
            .with_password(self.password)
            .with_time_check(true)
            .with_ca_cert(ca);
        if let Some(phase2) = phase2 {
            config = config.with_ttls_phase2_method(phase2);
        }
        controller
            .set_config(&Config::EapStation(config))
            .map_err(|_| "EAP driver configuration failed")?;
        // ESP-IDF copies the NUL-terminated domain and the mask here. The high
        // level esp-radio EAP configuration does not expose these two APIs.
        let result = unsafe {
            (
                esp_eap_client_set_domain_name(domain.as_ptr().cast()),
                esp_eap_client_set_eap_methods(method),
            )
        };
        if result != (0, 0) {
            return Err("could not enforce EAP method and RADIUS name validation");
        }
        Ok(())
    }
}

/// Wall clock for the EAP supplicant. esp-radio otherwise maps this libc
/// symbol to time since boot, which causes valid certificates to be rejected.
#[unsafe(no_mangle)]
extern "C" fn gettimeofday(time: *mut timeval, _: *mut core::ffi::c_void) -> i32 {
    let now = CLOCK_BASE_US.load(Ordering::Relaxed) + Instant::now().as_micros();
    if !time.is_null() {
        // The C caller supplies the writable timeval expected by libc.
        unsafe {
            time.write(timeval {
                tv_sec: now / 1_000_000,
                tv_usec: (now % 1_000_000) as u32,
            })
        };
    }
    0
}
