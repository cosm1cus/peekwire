//! Prints the traffic that passes through the proxy.
//!
//! ```sh
//! cargo run --example watch -- ca.pem
//! curl -x http://127.0.0.1:9090 --cacert ca.pem https://example.com
//! ```
//!
//! The root certificate is new on every run and its key is never written to disk.

use std::{error::Error, sync::Arc};

use peekwire_engine::{CertAuthority, Event, ProxyConfig, start};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args().nth(1).unwrap_or_else(|| "ca.pem".into());
    let ca = Arc::new(CertAuthority::generate()?);
    std::fs::write(&path, ca.cert_pem())?;

    let mut config = ProxyConfig::new(ca);
    config.listen = "127.0.0.1:9090".parse()?;
    let proxy = start(config, Arc::new(print)).await?;
    println!("listening on {}, root certificate in {path}", proxy.addr());
    tokio::signal::ctrl_c().await?;
    proxy.shutdown().await;
    Ok(())
}

fn print(event: Event) {
    match event {
        Event::Request {
            id,
            method,
            uri,
            version,
            headers,
            ..
        } => println!(
            "#{} -> {method} {uri} {version}, {} headers",
            id.0,
            headers.len()
        ),
        Event::Response {
            id,
            status,
            version,
            headers,
            ..
        } => println!("#{} <- {status} {version}, {} headers", id.0, headers.len()),
        Event::BodyChunk {
            id,
            direction,
            data,
        } => println!("#{} {direction:?} {} bytes", id.0, data.len()),
        other => println!("{other:?}"),
    }
}
