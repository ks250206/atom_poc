use embedded_graphics::{
    mono_font::{
        MonoTextStyle, MonoTextStyleBuilder,
        iso_8859_1::{FONT_6X10, FONT_10X20},
    },
    pixelcolor::Rgb565,
    prelude::*,
    text::{Baseline, Text},
};
use heapless::format;

use crate::sht40::Reading;

pub fn draw_labels<D: DrawTarget<Color = Rgb565>>(lcd: &mut D) -> Result<(), D::Error> {
    let title = MonoTextStyle::new(&FONT_6X10, Rgb565::CYAN);
    let label = MonoTextStyle::new(&FONT_6X10, Rgb565::CSS_LIGHT_GRAY);
    Text::with_baseline("ENV IV / SHT40", Point::new(9, 9), title, Baseline::Top).draw(lcd)?;
    Text::with_baseline("TEMPERATURE", Point::new(9, 33), label, Baseline::Top).draw(lcd)?;
    Text::with_baseline("HUMIDITY", Point::new(9, 78), label, Baseline::Top).draw(lcd)?;
    Ok(())
}

pub fn draw_reading<D: DrawTarget<Color = Rgb565>>(
    lcd: &mut D,
    reading: Option<Reading>,
) -> Result<(), D::Error> {
    let (temperature, humidity) = match reading {
        Some(reading) => (
            format!(16; "{:>6.1} °C", reading.temperature_c),
            format!(16; "{:>6.1} %RH", reading.humidity_rh),
        ),
        None => (
            format!(16; "{:>6} °C", "--"),
            format!(16; "{:>6} %RH", "--"),
        ),
    };
    let temperature = temperature.expect("temperature fits LCD field");
    let humidity = humidity.expect("humidity fits LCD field");
    let style = MonoTextStyleBuilder::new()
        .font(&FONT_10X20)
        .text_color(Rgb565::WHITE)
        .background_color(Rgb565::BLACK)
        .build();
    Text::with_baseline(&temperature, Point::new(9, 45), style, Baseline::Top).draw(lcd)?;
    Text::with_baseline(&humidity, Point::new(9, 90), style, Baseline::Top).draw(lcd)?;
    Ok(())
}
