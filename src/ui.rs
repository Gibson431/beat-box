//! Web UI: the ESP32-C3 runs its own Wi-Fi access point, a DHCP server and a
//! tiny HTTP server that serves the control page.
//!
//! Join the `beat-box` network (open, no password) and browse to
//! <http://192.168.2.1/>. The page has an LED pattern selector and a button
//! that prints "button pressed" on the serial console.
//!
//! Endpoints: `GET /patterns` lists pattern names as JSON, `GET /pattern`
//! returns the active pattern's name as plain text, and `POST /pattern/<name>`
//! activates one.

use core::net::{Ipv4Addr, SocketAddr, SocketAddrV4};

use core::fmt::{Debug, Display};

use edge_http::Method;
use edge_http::io::Error;
use edge_http::io::server::{Connection, Handler, Server};
use edge_nal::{TcpBind, TcpSplit, UdpBind};
use edge_nal_embassy::{Tcp, TcpBuffers, Udp, UdpBuffers};
use embassy_executor::Spawner;
use embassy_net::{Ipv4Cidr, Runner, Stack, StackResources, StaticConfigV4};
use embassy_time::Instant;
use embedded_io_async::{Read, Write};
use esp_hal::peripherals::WIFI;
use esp_println::println;
use esp_radio::wifi::ap::AccessPointConfig;
use esp_radio::wifi::{Config, Interface, WifiController};
use static_cell::StaticCell;

use crate::pattern;

const SSID: &str = "beat-box";
/// Concurrent HTTP connections (each holds a TCP socket and a request buffer).
const HTTP_TASKS: usize = 2;
const GATEWAY: Ipv4Addr = Ipv4Addr::new(192, 168, 2, 1);

// Static assets, embedded in flash at build time.
const INDEX_HTML: &[u8] = include_bytes!("../static/index.html");
const STYLE_CSS: &[u8] = include_bytes!("../static/style.css");
const APP_JS: &[u8] = include_bytes!("../static/app.js");

/// Brings up Wi-Fi (access point mode) and spawns the network + web tasks.
pub fn start(spawner: Spawner, wifi: WIFI<'static>) {
    let mut controller = WifiController::new(wifi, Default::default()).unwrap();
    controller
        .set_config(&Config::AccessPoint(
            AccessPointConfig::default().with_ssid(SSID.try_into().unwrap()),
        ))
        .unwrap();
    println!("wifi AP '{SSID}' up, browse to http://{GATEWAY}/");

    let (stack, runner) = embassy_net::new(
        Interface::access_point(),
        embassy_net::Config::ipv4_static(StaticConfigV4 {
            address: Ipv4Cidr::new(GATEWAY, 24),
            gateway: Some(GATEWAY),
            dns_servers: Default::default(),
        }),
        {
            static RESOURCES: StaticCell<StackResources<5>> = StaticCell::new();
            RESOURCES.init(StackResources::new())
        },
        0x6265_6174_626f_7821, // network seed; any value works
    );

    spawner.spawn(wifi_task(controller).unwrap());
    spawner.spawn(net_task(runner).unwrap());
    spawner.spawn(dhcp_task(stack).unwrap());
    spawner.spawn(web_task(stack).unwrap());
}

/// Keeps the Wi-Fi controller alive (dropping it would stop the access point).
#[embassy_executor::task]
async fn wifi_task(controller: WifiController<'static>) {
    let _controller = controller;
    core::future::pending::<()>().await;
}

#[embassy_executor::task]
async fn net_task(mut runner: Runner<'static, Interface>) {
    runner.run().await
}

/// Hands out addresses so phones/laptops can join without static config.
#[embassy_executor::task]
async fn dhcp_task(stack: Stack<'static>) {
    static BUFFERS: StaticCell<UdpBuffers<1, 1024, 1024, 4>> = StaticCell::new();
    let udp = Udp::new(stack, BUFFERS.init(UdpBuffers::new()));
    let mut socket = udp
        .bind(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 67)))
        .await
        .unwrap();

    let mut gw = [GATEWAY];
    let options = edge_dhcp::server::ServerOptions::new(GATEWAY, Some(&mut gw));
    let mut server = edge_dhcp::server::Server::<_, 8>::new(|| Instant::now().as_secs(), GATEWAY);
    let mut buf = [0u8; 1024];
    loop {
        if let Err(e) =
            edge_dhcp::io::server::run(&mut server, &options, &mut socket, &mut buf).await
        {
            println!("dhcp error: {e:?}");
        }
    }
}

#[embassy_executor::task]
async fn web_task(stack: Stack<'static>) {
    static BUFFERS: StaticCell<TcpBuffers<{ HTTP_TASKS }, 1024, 1024>> = StaticCell::new();
    let tcp = Tcp::new(stack, BUFFERS.init(TcpBuffers::new()));
    let acceptor = tcp
        .bind(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 80)))
        .await
        .unwrap();

    let mut server = Server::<HTTP_TASKS, 1024>::new();
    loop {
        if let Err(e) = server.run(Some(5_000), acceptor, Router).await {
            println!("http server error: {e:?}");
        }
    }
}

struct Router;

impl Handler for Router {
    type Error<E: Debug> = Error<E>;

    async fn handle<T, const N: usize>(
        &self,
        _task_id: impl Display + Copy,
        conn: &mut Connection<'_, T, N>,
    ) -> Result<(), Self::Error<T::Error>>
    where
        T: Read + Write + TcpSplit,
    {
        let headers = conn.headers()?;
        match (headers.method, headers.path) {
            (Method::Get, "/") => send(conn, "text/html", INDEX_HTML).await,
            (Method::Get, "/style.css") => send(conn, "text/css", STYLE_CSS).await,
            (Method::Get, "/app.js") => send(conn, "text/javascript", APP_JS).await,
            (Method::Get, "/pattern") => {
                send(conn, "text/plain", pattern::current().as_bytes()).await
            }
            (Method::Get, "/patterns") => send_pattern_list(conn).await,
            (Method::Post, path) if path.starts_with("/pattern/") => {
                if pattern::select(&path["/pattern/".len()..]) {
                    conn.initiate_response(204, Some("No Content"), &[]).await
                } else {
                    conn.initiate_response(404, Some("Not Found"), &[]).await
                }
            }
            (Method::Post, "/press") => {
                println!("button pressed");
                conn.initiate_response(204, Some("No Content"), &[]).await
            }
            _ => conn.initiate_response(404, Some("Not Found"), &[]).await,
        }
    }
}

async fn send<T, const N: usize>(
    conn: &mut Connection<'_, T, N>,
    content_type: &str,
    body: &[u8],
) -> Result<(), Error<T::Error>>
where
    T: Read + Write + TcpSplit,
{
    conn.initiate_response(200, Some("OK"), &[("Content-Type", content_type)])
        .await?;
    conn.write_all(body).await
}

/// Writes `["pulse","rainbow",...]`. Pattern names are plain identifiers, so no escaping is needed.
async fn send_pattern_list<T, const N: usize>(
    conn: &mut Connection<'_, T, N>,
) -> Result<(), Error<T::Error>>
where
    T: Read + Write + TcpSplit,
{
    conn.initiate_response(200, Some("OK"), &[("Content-Type", "application/json")])
        .await?;
    conn.write_all(b"[").await?;
    for (i, name) in pattern::NAMES.iter().enumerate() {
        if i > 0 {
            conn.write_all(b",").await?;
        }
        conn.write_all(b"\"").await?;
        conn.write_all(name.as_bytes()).await?;
        conn.write_all(b"\"").await?;
    }
    conn.write_all(b"]").await
}
