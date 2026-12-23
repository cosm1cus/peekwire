//! Hands the connections of one Windows program to PeekWire, even if that
//! program ignores a proxy. While it runs, all connections of the computer
//! come here through a network adapter of its own. Those of other programs go
//! on to their servers. Windows removes the adapter when this program ends,
//! no matter how, and then the network is as it was before.

#[cfg(windows)]
mod adapter;
#[cfg(windows)]
mod owner;
#[cfg(windows)]
mod relay;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            println!("failed: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use std::time::Duration;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let [library, proxy, program, seconds, mtu] = &args[..] else {
        return Err("usage: peekwire-capture <wintun.dll> <address of PeekWire> <program.exe> <seconds> <MTU>".into());
    };
    let mtu = mtu.parse()?;
    let time = Duration::from_secs(seconds.parse()?);
    // Before the adapter takes all connections.
    let relay = relay::Relay::new(proxy.parse()?, program);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let adapter = adapter::Adapter::open(library, mtu, relay.has_ipv6())?;
        adapter::wait_until_ready().await?;
        println!("connected");
        let _ = tokio::time::timeout(time, relay.run(adapter, mtu)).await;
        Ok::<_, Box<dyn std::error::Error>>(())
    })?;
    // Connections that are still open are not worth waiting for.
    runtime.shutdown_background();
    println!("disconnected");
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("only for Windows");
}
