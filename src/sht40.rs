use core::fmt;

use embassy_time::Timer;
use embedded_hal_async::i2c::I2c;

const ADDRESS: u8 = 0x44;
const MEASURE_HIGH_PRECISION: u8 = 0xfd;

pub struct Reading {
    pub temperature_c: f32,
    pub humidity_rh: f32,
}

pub enum Error<E> {
    I2c(E),
    Checksum,
}

impl<E: fmt::Display> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::I2c(error) => write!(f, "I2C error: {error}"),
            Self::Checksum => f.write_str("CRC mismatch"),
        }
    }
}

pub async fn measure<B: I2c>(bus: &mut B) -> Result<Reading, Error<B::Error>> {
    bus.write(ADDRESS, &[MEASURE_HIGH_PRECISION])
        .await
        .map_err(Error::I2c)?;
    Timer::after_millis(10).await;

    let mut frame = [0; 6];
    bus.read(ADDRESS, &mut frame).await.map_err(Error::I2c)?;
    let [t_msb, t_lsb, t_crc, rh_msb, rh_lsb, rh_crc] = frame;
    let temperature = [t_msb, t_lsb];
    let humidity = [rh_msb, rh_lsb];

    if crc8(temperature) != t_crc || crc8(humidity) != rh_crc {
        return Err(Error::Checksum);
    }

    let temperature = f32::from(u16::from_be_bytes(temperature));
    let humidity = f32::from(u16::from_be_bytes(humidity));
    Ok(Reading {
        temperature_c: -45.0 + 175.0 * temperature / 65_535.0,
        humidity_rh: (-6.0 + 125.0 * humidity / 65_535.0).clamp(0.0, 100.0),
    })
}

fn crc8(word: [u8; 2]) -> u8 {
    let mut crc = 0xff;
    for byte in word {
        crc ^= byte;
        for _ in 0..8 {
            let polynomial = if crc & 0x80 != 0 { 0x31 } else { 0 };
            crc = (crc << 1) ^ polynomial;
        }
    }
    crc
}
