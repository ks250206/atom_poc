#![no_std]
#![no_main]

#[cfg(feature = "tailscale")]
extern crate alloc;

#[cfg(feature = "tailscale")]
mod device_name;
mod display;
#[cfg(feature = "tailscale")]
mod readings;
mod sht40;
#[cfg(feature = "tailscale")]
mod tailnet;

use embassy_executor::Spawner;
use embassy_time::{Duration, Ticker};
use embedded_graphics::{pixelcolor::Rgb565, prelude::*};
use embedded_hal_bus::spi::ExclusiveDevice;
use esp_backtrace as _;
use esp_hal::{
    delay::Delay,
    gpio::{Level, Output, OutputConfig},
    i2c::master::{BusTimeout, Config as I2cConfig, I2c},
    spi::master::{Config as SpiConfig, Spi},
    time::Rate,
    timer::timg::TimerGroup,
};
use mipidsi::{Builder, interface::SpiInterface, models::GC9107};

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    #[cfg(feature = "tailscale")]
    {
        use esp_hal::ram;
        esp_alloc::heap_allocator!(size: 190 * 1024);
        esp_alloc::heap_allocator!(#[ram(reclaimed)] size: 60 * 1024);
    }
    let config = esp_hal::Config::default();
    #[cfg(feature = "tailscale")]
    let config = config.with_cpu_clock(esp_hal::clock::CpuClock::max());
    let p = esp_hal::init(config);
    #[cfg(feature = "tailscale")]
    let serial_rx = esp_log::init_usb_split!(p);
    #[cfg(not(feature = "tailscale"))]
    esp_log::init_usb!(p);
    esp_rtos::start(TimerGroup::new(p.TIMG0).timer0);
    log::info!("AtomS3 + ENV IV: SHT40 (0x44), SDA GPIO2, SCL GPIO1");

    let mut i2c = I2c::new(
        p.I2C0,
        I2cConfig::default().with_timeout(BusTimeout::BusCycles(1_000)),
    )
    .expect("I2C configuration")
    .with_sda(p.GPIO2)
    .with_scl(p.GPIO1)
    .into_async();

    let spi = Spi::new(
        p.SPI3,
        SpiConfig::default().with_frequency(Rate::from_mhz(20)),
    )
    .expect("LCD SPI configuration")
    .with_sck(p.GPIO17)
    .with_mosi(p.GPIO21);
    let cs = Output::new(p.GPIO15, Level::High, OutputConfig::default());
    let dc = Output::new(p.GPIO33, Level::Low, OutputConfig::default());
    let reset = Output::new(p.GPIO34, Level::High, OutputConfig::default());
    let mut backlight = Output::new(p.GPIO16, Level::Low, OutputConfig::default());
    let device = ExclusiveDevice::new(spi, cs, Delay::new()).expect("LCD chip select");
    let mut spi_buffer = [0; 512];
    let interface = SpiInterface::new(device, dc, &mut spi_buffer);
    let mut lcd = Builder::new(GC9107, interface)
        .reset_pin(reset)
        .display_size(128, 128)
        // The AtomS3 uses the last 128 rows of the controller's 160-row RAM.
        .display_offset(0, 32)
        .init(&mut Delay::new())
        .expect("GC9107 initialization");
    lcd.clear(Rgb565::BLACK).expect("LCD clear");
    display::draw_labels(&mut lcd).expect("LCD labels");
    backlight.set_high();

    #[cfg(feature = "tailscale")]
    tailnet::start(spawner, p.WIFI, p.FLASH, serial_rx);
    #[cfg(not(feature = "tailscale"))]
    let _ = spawner;

    let mut ticker = Ticker::every(Duration::from_secs(1));
    loop {
        let reading = match sht40::measure(&mut i2c).await {
            Ok(reading) => {
                log::info!(
                    "SHT40: {:.2} C, {:.2} %RH",
                    reading.temperature_c,
                    reading.humidity_rh
                );
                Some(reading)
            }
            Err(error) => {
                log::warn!("SHT40: {error}");
                None
            }
        };

        #[cfg(feature = "tailscale")]
        readings::update(reading.as_ref());
        if let Err(error) = display::draw_reading(&mut lcd, reading) {
            log::warn!("LCD update failed: {error:?}");
        }
        ticker.next().await;
    }
}
