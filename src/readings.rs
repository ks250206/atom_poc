use alloc::{borrow::Cow, format};
use core::cell::Cell;

use critical_section::Mutex;
use embassy_time::{Duration, Timer, with_timeout};
use embedded_io_async::{Read, Write};
use mesh_embassy::{Mesh, TcpError, TcpStream};

use crate::sht40::Reading;

const PORT: u16 = 8080;
const DASHBOARD: &str = include_str!("../dashboard.html");
const JSON: &str = "application/json";
static LATEST: Mutex<Cell<Option<(f32, f32)>>> = Mutex::new(Cell::new(None));

pub fn update(reading: Option<&Reading>) {
    let reading = reading.map(|reading| (reading.temperature_c, reading.humidity_rh));
    critical_section::with(|section| LATEST.borrow(section).set(reading));
}

pub async fn serve(mesh: &Mesh, device_name: &str) {
    log::info!("TAILNET_READINGS {device_name} port {PORT} / and /reading");
    loop {
        match mesh.accept(PORT).await {
            Ok(mut client) => {
                let _ = with_timeout(Duration::from_secs(5), reply(&mut client, device_name)).await;
            }
            Err(error) => {
                log::warn!("Tailnet readings accept: {error}");
                Timer::after_millis(250).await;
            }
        }
    }
}

async fn reply(client: &mut TcpStream<'_>, device_name: &str) -> Result<(), TcpError> {
    let mut request = [0u8; 2048];
    let mut received = 0;
    let complete = loop {
        if received == request.len() {
            break false;
        }
        let count = client.read(&mut request[received..]).await?;
        if count == 0 {
            return Ok(());
        }
        received += count;
        if request[..received]
            .windows(4)
            .any(|bytes| bytes == b"\r\n\r\n")
        {
            break true;
        }
    };
    let (status, content_type, body) = if !complete {
        (
            "431 Request Header Fields Too Large",
            JSON,
            Cow::Borrowed(r#"{"error":"header_too_large"}"#),
        )
    } else {
        let mut line = request[..received]
            .split(|&byte| byte == b'\r')
            .next()
            .unwrap_or_default()
            .split(|&byte| byte == b' ');
        match (line.next(), line.next()) {
            (Some(b"GET"), Some(b"/")) => (
                "200 OK",
                "text/html; charset=utf-8",
                Cow::Borrowed(DASHBOARD),
            ),
            (Some(b"GET"), Some(b"/reading")) => {
                match critical_section::with(|section| LATEST.borrow(section).get()) {
                    Some((temperature_c, humidity_rh)) => (
                        "200 OK",
                        JSON,
                        Cow::Owned(format!(
                            r#"{{"device_name":"{device_name}","temperature_c":{temperature_c:.2},"humidity_rh":{humidity_rh:.2}}}"#
                        )),
                    ),
                    None => (
                        "503 Service Unavailable",
                        JSON,
                        Cow::Owned(format!(
                            r#"{{"device_name":"{device_name}","error":"sensor_unavailable"}}"#
                        )),
                    ),
                }
            }
            (Some(b"GET"), _) => (
                "404 Not Found",
                JSON,
                Cow::Borrowed(r#"{"error":"not_found"}"#),
            ),
            _ => (
                "405 Method Not Allowed",
                JSON,
                Cow::Borrowed(r#"{"error":"method_not_allowed"}"#),
            ),
        }
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    client.write_all(header.as_bytes()).await?;
    client.write_all(body.as_bytes()).await?;
    client.flush().await
}
