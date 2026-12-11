use alloc::{format, vec};
use arkitekt_embassy::conn::{Transport, Verify, open_owned};
use core::net::{IpAddr, SocketAddr};
use embassy_net::{
    Stack,
    dns::{DnsQueryType, DnsSocket},
    tcp::client::{TcpClient, TcpClientState, TcpConnection},
    udp::UdpSocket,
};
use embassy_time::{Duration, with_timeout};
use mesh_embassy::{Dial, DialError, Tls, Udp, mesh_core::random};
use static_cell::StaticCell;

const SOCKETS: usize = 3;
const TCP_RX: usize = 4096;
const TCP_TX: usize = 2048;

pub struct NetworkDial {
    tcp: TcpClient<'static, SOCKETS, TCP_RX, TCP_TX>,
    dns: DnsSocket<'static>,
    roots: Verify,
}

impl NetworkDial {
    pub fn new(stack: Stack<'static>, dns: DnsSocket<'static>) -> Self {
        static STATE: StaticCell<TcpClientState<SOCKETS, TCP_RX, TCP_TX>> = StaticCell::new();
        Self {
            tcp: TcpClient::new(stack, STATE.init(TcpClientState::new())),
            dns,
            roots: Verify::Roots(vec![
                include_bytes!("../../certs/isrg-root-x1.der").to_vec(),
                include_bytes!("../../certs/isrg-root-x2.der").to_vec(),
                include_bytes!("../../certs/isrg-root-ye.der").to_vec(),
            ]),
        }
    }
}

impl Dial for NetworkDial {
    type Conn<'a> = Transport<'a, TcpConnection<'a, SOCKETS, TCP_RX, TCP_TX>>;

    async fn dial<'a>(
        &'a self,
        host: &str,
        port: u16,
        tls: Tls<'_>,
    ) -> Result<Self::Conn<'a>, DialError> {
        // The relay map may supply an IP separately from the certificate name.
        // Resolve the named host so SNI and name verification use that name.
        let name = match tls {
            Tls::None => host,
            Tls::Verify(name) | Tls::Unverified(name) => name,
        };
        let result = open_owned(
            &self.tcp,
            &self.dns,
            tls != Tls::None,
            name,
            port,
            &self.roots,
        )
        .await
        .map_err(DialError);
        if let Err(error) = &result {
            log::warn!("Tailnet dial: {error}");
        }
        result
    }
}

pub struct NetworkUdp<'a> {
    pub stack: Stack<'static>,
    pub socket: UdpSocket<'a>,
}

impl Udp for NetworkUdp<'_> {
    type Error = DialError;

    async fn send_to(&self, data: &[u8], to: SocketAddr) -> Result<(), DialError> {
        self.socket
            .send_to(data, to)
            .await
            .map_err(|error| DialError(format!("{error:?}")))
    }

    async fn recv_from(&self, buf: &mut [u8]) -> Result<(usize, SocketAddr), DialError> {
        self.socket
            .recv_from(buf)
            .await
            .map(|(count, meta)| (count, meta.endpoint.into()))
            .map_err(|error| DialError(format!("{error:?}")))
    }

    fn local_port(&self) -> u16 {
        self.socket.endpoint().port
    }

    fn local_endpoint(&self) -> Option<SocketAddr> {
        let ip = self.stack.config_v4()?.address.address();
        Some(SocketAddr::new(IpAddr::V4(ip), self.local_port()))
    }
}

pub async fn synchronize_clock(socket: &UdpSocket<'_>, dns: &DnsSocket<'_>) -> Option<i64> {
    for host in ["time.cloudflare.com", "time.google.com"] {
        let result = with_timeout(Duration::from_secs(6), async {
            let addresses = dns.query(host, DnsQueryType::A).await.ok()?;
            let addr = SocketAddr::new((*addresses.first()?).into(), 123);
            let mut request = [0u8; 48];
            request[0] = 0x23; // NTPv4 client
            random::fill(&mut request[40..48]);
            socket.send_to(&request, addr).await.ok()?;
            let mut reply = [0u8; 128];
            loop {
                let (len, metadata) = socket.recv_from(&mut reply).await.ok()?;
                if SocketAddr::from(metadata.endpoint) != addr
                    || len < 48
                    || reply[0] & 0b111 != 4
                    || reply[0] >> 6 == 3
                    || !(1..=15).contains(&reply[1])
                    || reply[24..32] != request[40..48]
                {
                    continue;
                }
                let seconds = u32::from_be_bytes(reply[40..44].try_into().unwrap());
                let unix = i64::from(seconds).checked_sub(2_208_988_800)?;
                // Reject responses earlier than 2025, including an unset clock.
                if unix < 1_735_689_600 {
                    return None;
                }
                let fraction = i64::from(u32::from_be_bytes(reply[44..48].try_into().unwrap()));
                return Some(unix * 1_000_000 + ((fraction * 1_000_000) >> 32));
            }
        })
        .await;
        if let Ok(Some(time)) = result {
            return Some(time);
        }
    }
    None
}
