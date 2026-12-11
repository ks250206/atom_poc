use alloc::string::String;

#[derive(serde::Deserialize)]
pub struct EnterpriseSettings {
    #[cfg(target_os = "espidf")]
    #[serde(default)]
    pub device_name: Option<String>,
    pub ssid: String,
    pub username: String,
    pub password: String,
    pub anonymous_identity: String,
    pub server_name: String,
    pub method: String,
    pub phase2: String,
    pub ca_pem: String,
    pub unix_seconds: u64,
}
