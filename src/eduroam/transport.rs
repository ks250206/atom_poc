use std::{
    cell::RefCell,
    future::Future,
    io::{Read as _, Write as _},
    net::{Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket},
    os::fd::{AsRawFd, IntoRawFd},
    pin::Pin,
    task::{Context, Poll},
};

use embassy_time::{Duration, Timer};
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use esp_idf_svc::{
    sys::EspError,
    tls::{Config as TlsConfig, EspAsyncTls, PollableSocket, Socket},
};
use mesh_embassy::{Dial, DialError, Tls, Udp};

const RETRY: Duration = Duration::from_millis(10);

pub struct NetworkUdp {
    socket: UdpSocket,
    local_ip: Ipv4Addr,
}

impl NetworkUdp {
    pub fn bind(local_ip: Ipv4Addr) -> std::io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 41641))?;
        socket.set_nonblocking(true)?;
        Ok(Self { socket, local_ip })
    }
}

impl Udp for NetworkUdp {
    type Error = std::io::Error;

    async fn send_to(&self, data: &[u8], to: SocketAddr) -> std::io::Result<()> {
        loop {
            match self.socket.send_to(data, to) {
                Ok(_) => return Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    Timer::after(RETRY).await
                }
                Err(error) => return Err(error),
            }
        }
    }

    async fn recv_from(&self, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
        loop {
            match self.socket.recv_from(buf) {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    Timer::after(RETRY).await
                }
                result => return result,
            }
        }
    }

    fn local_port(&self) -> u16 {
        41641
    }

    fn local_endpoint(&self) -> Option<SocketAddr> {
        Some(SocketAddr::from((self.local_ip, self.local_port())))
    }
}

pub struct NetDial;

impl Dial for NetDial {
    type Conn<'a> = Transport;

    async fn dial<'a>(
        &'a self,
        host: &str,
        port: u16,
        tls: Tls<'_>,
    ) -> Result<Self::Conn<'a>, DialError> {
        let address = (host, port)
            .to_socket_addrs()
            .map_err(|error| DialError(format!("resolve {host}: {error}")))?
            .find(SocketAddr::is_ipv4)
            .ok_or_else(|| DialError(format!("no IPv4 address for {host}")))?;
        let tcp = TcpStream::connect_timeout(&address, std::time::Duration::from_secs(3))
            .map_err(|error| DialError(format!("connect {host}:{port}: {error}")))?;
        tcp.set_nonblocking(true)
            .map_err(|error| DialError(error.to_string()))?;
        let name = match tls {
            Tls::None => return Ok(Transport::Plain(NetworkTcp(tcp))),
            Tls::Verify(name) | Tls::Unverified(name) => name,
        };
        let mut connection = EspAsyncTls::adopt(TlsSocket {
            tcp: Some(tcp),
            delay: RefCell::new(None),
        })
        .map_err(|error| DialError(format!("TLS socket for {name}: {error}")))?;
        let config = TlsConfig {
            common_name: Some(name),
            use_crt_bundle_attach: true,
            skip_common_name: false,
            ..TlsConfig::new()
        };
        connection
            .negotiate(name, &config)
            .await
            .map_err(|error| DialError(format!("TLS with {name}:{port}: {error}")))?;
        let heap = unsafe { esp_idf_svc::sys::esp_get_free_heap_size() };
        log::info!("Tailnet TLS ready: {name}:{port} ({heap} bytes heap free)");
        Ok(Transport::Tls(connection))
    }
}

pub enum Transport {
    Plain(NetworkTcp),
    Tls(EspAsyncTls<TlsSocket>),
}

impl ErrorType for Transport {
    type Error = TcpError;
}

impl Read for Transport {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TcpError> {
        match self {
            Self::Plain(tcp) => tcp.read(buf).await,
            Self::Tls(tls) => EspAsyncTls::read(tls, buf).await.map_err(TcpError::tls),
        }
    }
}

impl Write for Transport {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, TcpError> {
        match self {
            Self::Plain(tcp) => tcp.write(buf).await,
            Self::Tls(tls) => EspAsyncTls::write(tls, buf).await.map_err(TcpError::tls),
        }
    }

    async fn flush(&mut self) -> Result<(), TcpError> {
        Ok(())
    }
}

pub struct TlsSocket {
    tcp: Option<TcpStream>,
    delay: RefCell<Option<Timer>>,
}

impl Socket for TlsSocket {
    fn handle(&self) -> i32 {
        self.tcp.as_ref().expect("active TLS socket").as_raw_fd()
    }

    fn release(&mut self) -> Result<(), EspError> {
        // ESP-TLS closes the socket after taking ownership from TcpStream.
        if let Some(tcp) = self.tcp.take() {
            let _ = tcp.into_raw_fd();
        }
        Ok(())
    }
}

impl TlsSocket {
    fn poll_retry(&self, context: &mut Context<'_>) -> Poll<Result<(), EspError>> {
        let mut delay = self.delay.borrow_mut();
        let timer = delay.get_or_insert_with(|| Timer::after(RETRY));
        if Pin::new(timer).poll(context).is_ready() {
            *delay = None;
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        }
    }
}

impl PollableSocket for TlsSocket {
    fn poll_readable(&self, context: &mut Context<'_>) -> Poll<Result<(), EspError>> {
        self.poll_retry(context)
    }

    fn poll_writable(&self, context: &mut Context<'_>) -> Poll<Result<(), EspError>> {
        self.poll_retry(context)
    }
}

pub struct NetworkTcp(TcpStream);

#[derive(Debug)]
pub struct TcpError(std::io::Error);

impl TcpError {
    fn tls(error: EspError) -> Self {
        Self(std::io::Error::other(error))
    }
}

impl std::fmt::Display for TcpError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::error::Error for TcpError {}

impl embedded_io_async::Error for TcpError {
    fn kind(&self) -> ErrorKind {
        match self.0.kind() {
            std::io::ErrorKind::NotConnected => ErrorKind::NotConnected,
            std::io::ErrorKind::BrokenPipe => ErrorKind::BrokenPipe,
            std::io::ErrorKind::TimedOut => ErrorKind::TimedOut,
            _ => ErrorKind::Other,
        }
    }
}

impl ErrorType for NetworkTcp {
    type Error = TcpError;
}

impl Read for NetworkTcp {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TcpError> {
        loop {
            match self.0.read(buf) {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    Timer::after(RETRY).await
                }
                result => return result.map_err(TcpError),
            }
        }
    }
}

impl Write for NetworkTcp {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, TcpError> {
        loop {
            match self.0.write(buf) {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    Timer::after(RETRY).await
                }
                result => return result.map_err(TcpError),
            }
        }
    }

    async fn flush(&mut self) -> Result<(), TcpError> {
        Ok(()) // TcpStream writes directly into the socket's send buffer.
    }
}
