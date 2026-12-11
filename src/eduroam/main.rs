extern crate alloc;

#[path = "../device_name.rs"]
mod device_name;
#[path = "../display.rs"]
mod display;
#[path = "../enterprise_settings.rs"]
mod enterprise_settings;
mod network;
#[path = "../readings.rs"]
mod readings;
#[path = "../sht40.rs"]
mod sht40;
mod transport;

use embassy_executor::Spawner;
use embassy_time::{Duration, Ticker};
use embedded_graphics::{pixelcolor::Rgb565, prelude::*};
use embedded_hal_async::i2c::{ErrorType, I2c, Operation};
use esp_idf_svc::hal::{
    delay::Ets,
    gpio::{AnyInputPin, PinDriver},
    i2c::{I2cConfig, I2cDriver},
    peripherals::Peripherals,
    spi::{
        SpiDeviceDriver,
        config::{Config, DriverConfig},
    },
    units::FromValueType,
};
use mipidsi::{Builder, interface::SpiInterface, models::GC9107};

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    std::panic::set_hook(Box::new(|panic| log::error!("Rust panicked: {panic}")));
    let p = Peripherals::take().expect("ESP-IDF peripherals");
    let pins = p.pins;
    let i2c = I2cDriver::new(
        p.i2c0,
        pins.gpio2,
        pins.gpio1,
        &I2cConfig::new().baudrate(100.kHz().into()),
    )
    .expect("Grove I2C");
    let mut i2c = I2cAdapter(i2c);
    let spi = SpiDeviceDriver::new_single(
        p.spi3,
        pins.gpio17,
        pins.gpio21,
        None::<AnyInputPin>,
        Some(pins.gpio15),
        &DriverConfig::new(),
        &Config::new().baudrate(20.MHz().into()),
    )
    .expect("LCD SPI");
    let dc = PinDriver::output(pins.gpio33).expect("LCD data/command");
    let reset = PinDriver::output(pins.gpio34).expect("LCD reset");
    let mut backlight = PinDriver::output(pins.gpio16).expect("LCD backlight");
    let mut spi_buffer = [0; 512];
    let mut lcd = Builder::new(GC9107, SpiInterface::new(spi, dc, &mut spi_buffer))
        .reset_pin(reset)
        .display_size(128, 128)
        .display_offset(0, 32)
        .init(&mut Ets)
        .expect("GC9107 initialization");
    lcd.clear(Rgb565::BLACK).expect("LCD clear");
    display::draw_labels(&mut lcd).expect("LCD labels");
    backlight.set_high().expect("LCD backlight");

    spawner.spawn(network::run(p.modem).expect("network task"));
    log::info!("AtomS3 + ENV IV (Embassy / ESP-IDF Wi-Fi)");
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
        readings::update(reading.as_ref());
        if let Err(error) = display::draw_reading(&mut lcd, reading) {
            log::warn!("LCD update failed: {error:?}");
        }
        ticker.next().await;
    }
}

struct I2cAdapter<'a>(I2cDriver<'a>);

impl ErrorType for I2cAdapter<'_> {
    type Error = <I2cDriver<'static> as embedded_hal::i2c::ErrorType>::Error;
}

impl I2c for I2cAdapter<'_> {
    async fn transaction(
        &mut self,
        address: u8,
        operations: &mut [Operation<'_>],
    ) -> Result<(), Self::Error> {
        embedded_hal::i2c::I2c::transaction(&mut self.0, address, operations)
    }
}
