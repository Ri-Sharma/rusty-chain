use crate::net::{
    connect_and_spawn, spawn_peer,
};
use clap::Parser;
use std::collections::HashSet;
use std::error::Error;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
// use tokio::net::unix::SocketAddr;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

mod net;

#[derive(Parser)]
struct Args {
    #[arg(long)]
    port: u16,

    #[arg(long)]
    peer: Vec<SocketAddr>,
}

pub type PeerBook = Arc<Mutex<HashSet<SocketAddr>>>;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
    info!("INIT!!");

    let args = Args::parse();
    let my_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), args.port);
    let peer_book: PeerBook = Arc::new(Mutex::new(HashSet::new()));

    // Bind to our port;
    let listener = TcpListener::bind(my_addr).await?;

    // Register peers
    for peer in args.peer {
        // set.insert(peer);
        connect_and_spawn(peer, my_addr, Arc::clone(&peer_book));
    }

    // Listen to incoming requests.
    loop {
        let incoming = listener.accept().await;

        match incoming {
            Ok((stream, socketAddr)) => {
                spawn_peer(stream, socketAddr, my_addr, Arc::clone(&peer_book));
            }
            Err(e) => {
                error!("Something went wrong with the incoming TCP connection {e}.")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    
    

    // #[test]
    // fn verify_cli() {
    //     Args::parse().debug_assert();
    // }
}
