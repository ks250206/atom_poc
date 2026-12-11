//! The AtomS3 transport, persistent identity and USB provisioning for the tailnet node.

mod config;
mod enterprise;
mod transport;

use alloc::{sync::Arc, vec};
use arkitekt_embassy::runtime::{Embassy, Entropy};
use embassy_executor::{SendSpawner, Spawner};
use embassy_futures::select::{Either, select};
use embassy_net::{Runner, StackResources, dns::DnsSocket, udp::UdpSocket};
use embassy_time::Timer;
use esp_hal::{
    Blocking,
    flash::Flash,
    peripherals::{FLASH, WIFI},
    rng::Trng,
    usb::usb_serial_jtag::UsbSerialJtagRx,
};
use esp_radio::wifi::{
    AuthenticationMethodConfig, Config, ControllerConfig, Interface, WifiController,
    sta::StationConfig,
};
use mesh_core::control::session::{Refusal, SessionError};
use mesh_embassy::{Config as MeshConfig, Mesh, MeshError, mesh_core};
use static_cell::StaticCell;

use config::{ConfigStore, WifiProfile, receive_wifi};
use transport::{NetworkDial, NetworkUdp, synchronize_clock};

const HOSTNAME: &str = "atoms3-env";

pub fn start(
    spawner: Spawner,
    wifi: WIFI<'static>,
    flash: FLASH<'static>,
    serial: UsbSerialJtagRx<'static, Blocking>,
) {
    spawner.spawn(tailnet_task(spawner.make_send(), wifi, flash, serial).unwrap());
}

#[embassy_executor::task]
async fn tailnet_task(
    spawner: SendSpawner,
    wifi: WIFI<'static>,
    flash: FLASH<'static>,
    mut serial: UsbSerialJtagRx<'static, Blocking>,
) {
    let mut flash = match Flash::new(flash, Default::default()) {
        Ok(flash) => flash,
        Err(error) => {
            log::error!("Tailnet flash configuration: {error:?}");
            return;
        }
    };
    let mut store = match ConfigStore::open(&mut flash) {
        Ok(store) => store,
        Err(error) => {
            log::error!("Tailnet configuration partition: {error:?}. Flash with partitions.csv");
            return;
        }
    };
    let mut settings = match store.wifi() {
        Ok(settings) => settings.map(WifiProfile::Personal),
        Err(error) => {
            log::error!("Wi-Fi configuration read: {error:?}");
            return;
        }
    };
    let mut controller = match WifiController::new(wifi, ControllerConfig::default()) {
        Ok(controller) => controller,
        Err(error) => {
            log::error!("Wi-Fi driver: {error:?}");
            return;
        }
    };

    // A new configuration can replace saved credentials during a failed connection.
    loop {
        let profile = if let Some(wifi) = settings.take() {
            wifi
        } else {
            log::info!("WIFI_SETUP_READY");
            receive_wifi(&mut serial).await
        };
        let wifi = match profile {
            WifiProfile::Personal(wifi) => wifi,
            WifiProfile::Enterprise(settings) => {
                if let Err(error) = settings.configure(&mut controller) {
                    log::error!("EDUROAM_SETUP_ERROR {error}");
                    return;
                }
                match controller.connect_async().await {
                    Ok(_) => {
                        log::info!("WIFI_CONNECTED");
                        break;
                    }
                    Err(error) => {
                        log::error!("EDUROAM_SETUP_ERROR {error:?}");
                        return;
                    }
                }
            }
        };
        let auth = if wifi.password.is_empty() {
            AuthenticationMethodConfig::Open
        } else {
            let Ok(password) = wifi.password.as_str().try_into() else {
                log::warn!("Wi-Fi password format rejected");
                continue;
            };
            AuthenticationMethodConfig::Wpa2Personal(password)
        };
        let Ok(ssid) = wifi.ssid.as_str().try_into() else {
            log::warn!("Wi-Fi SSID format rejected");
            continue;
        };
        let config = Config::Station(
            StationConfig::default()
                .with_ssid(ssid)
                .with_authentication(auth),
        );
        if let Err(error) = controller.set_config(&config) {
            log::warn!("Wi-Fi setting rejected: {error:?}");
            continue;
        }
        match controller.connect_async().await {
            Ok(_) => {
                if !matches!(store.wifi(), Ok(Some(old)) if old.ssid == wifi.ssid && old.password == wifi.password)
                    && let Err(error) = store.save_wifi(&wifi)
                {
                    log::error!("Wi-Fi configuration save: {error:?}");
                    return;
                }
                log::info!("WIFI_CONNECTED");
                break;
            }
            Err(error) => log::warn!("Wi-Fi connection: {error:?}"),
        }
        log::info!("WIFI_SETUP_READY");
        settings = Some(
            match select(receive_wifi(&mut serial), Timer::after_secs(8)).await {
                Either::First(new) => new,
                Either::Second(()) => WifiProfile::Personal(wifi),
            },
        );
    }

    let Ok(_trng) = Trng::try_new() else {
        log::error!("Wi-Fi did not enable a hardware entropy source");
        return;
    };
    // The radio controller remains alive throughout the lifetime of the mesh.
    mesh_core::random::set_source(random_bytes);

    static RESOURCES: StaticCell<StackResources<8>> = StaticCell::new();
    let (stack, runner) = embassy_net::new(
        Interface::station(),
        embassy_net::Config::dhcpv4(Default::default()),
        RESOURCES.init(StackResources::new()),
        mesh_core::random::u64(),
    );
    let tasks = async {
        stack.wait_config_up().await;
        log::info!("WIFI_DHCP_READY");
        let mut rx_meta = [embassy_net::udp::PacketMetadata::EMPTY; 4];
        let mut tx_meta = [embassy_net::udp::PacketMetadata::EMPTY; 4];
        let mut rx_buf = vec![0; 6144];
        let mut tx_buf = vec![0; 6144];
        let mut socket =
            UdpSocket::new(stack, &mut rx_meta, &mut rx_buf, &mut tx_meta, &mut tx_buf);
        if let Err(error) = socket.bind(41641) {
            log::error!("Tailnet UDP bind: {error:?}");
            return;
        }
        let dns = DnsSocket::new(stack);
        let unix_micros = loop {
            if let Some(time) = synchronize_clock(&socket, &dns).await {
                break time;
            }
            log::warn!("SNTP: waiting for UTC before starting TLS");
            Timer::after_secs(10).await;
        };
        let runtime = Arc::new(Embassy::new(spawner, HardwareEntropy));
        runtime.set_wall_clock(unix_micros);
        if arkitekt_spec::rt::install(runtime).is_err() {
            log::error!("TLS runtime already installed");
            return;
        }
        mesh_core::time::set_wall_clock(|| {
            core::time::Duration::from_micros(
                arkitekt_spec::rt::current().wall_clock_micros() as u64
            )
        });
        let (machine, node) = match store.keys() {
            Ok(keys) => keys,
            Err(error) => {
                log::error!("Tailnet identity storage: {error:?}");
                return;
            }
        };
        let mut config =
            MeshConfig::small("https://controlplane.tailscale.com".into(), machine, node);
        config.hostname = HOSTNAME.into();
        config.settings.tcp_buffer = 4096;
        config.settings.listen_buffer = 4096;
        config.settings.max_active_peers = 4;
        config.derp_queue = 8;
        config.http2.header_table_size = 1024;
        let udp = NetworkUdp { stack, socket };
        let dial = NetworkDial::new(stack, dns);
        let mesh = Mesh::new(config.clone());
        let mut last_login = None;
        loop {
            log::info!(
                "Tailnet connecting, heap free: {} bytes",
                esp_alloc::HEAP.free()
            );
            let joined = async {
                mesh.joined().await;
                log::info!("TAILNET_JOINED {:?}", mesh.addresses());
                core::future::pending::<()>().await;
            };
            match select(mesh.run(&udp, &dial), joined).await {
                Either::First(Err(MeshError::Control(SessionError::Refused(
                    Refusal::NeedsLogin(Some(url)),
                )))) => {
                    if last_login.as_ref() != Some(&url) {
                        log::info!("TAILNET_LOGIN {url}");
                        last_login = Some(url);
                    }
                }
                Either::First(Err(error)) => log::warn!("Tailnet retry: {error}"),
                _ => return,
            }
            Timer::after_secs(8).await;
            mesh.restart(config.clone());
        }
    };
    let _ = select(tasks, select(run_network(runner), reconnect(controller))).await;
}

fn random_bytes(bytes: &mut [u8]) {
    // Wi-Fi keeps the RF entropy source enabled. Failing closed avoids using
    // the pseudo-random fallback when radio entropy is not available.
    Trng::try_new().expect("Wi-Fi hardware entropy").read(bytes);
}

struct HardwareEntropy;

impl Entropy for HardwareEntropy {
    fn fill(&self, bytes: &mut [u8]) {
        random_bytes(bytes);
    }
}

async fn run_network(mut runner: Runner<'static, Interface>) {
    runner.run().await;
}

async fn reconnect(mut controller: WifiController<'static>) {
    loop {
        if controller.is_connected() {
            let _ = controller.wait_for_disconnect_async().await;
        } else if let Err(error) = controller.connect_async().await {
            log::warn!("Wi-Fi reconnect: {error:?}");
            Timer::after_secs(4).await;
        }
    }
}
