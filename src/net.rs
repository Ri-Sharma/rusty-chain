use crate::PeerBook;
use crate::net::WireMessage::{Hello, Peers, Ping, Pong};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;
use tracing::{error, info};

const MAX_FRAME: usize = 4 * 1024 * 1024;
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum WireMessage {
    Hello { listen_port: u16, best_height: u64 },
    Peers(Vec<SocketAddr>),
    Ping(u64),
    Pong(u64),
}

#[derive(Debug)]
pub enum NetError {
    Io(std::io::Error),
    Serde(bincode::Error),
    OversizedFrame,
    DuplicateConnection,
    InvalidMessage,
}

impl From<std::io::Error> for NetError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<bincode::Error> for NetError {
    fn from(e: bincode::Error) -> Self {
        Self::Serde(e)
    }
}

pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    msg: &WireMessage,
) -> Result<(), NetError> {
    let content = bincode::serialize(msg)?;
    if content.len() > MAX_FRAME {
        return Err(NetError::OversizedFrame);
    }

    // length prefix (4-byte big-endian)
    writer.write_u32(content.len() as u32).await?;

    writer.write_all(&content).await?;
    writer.flush().await?;

    Ok(())
}

pub async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<WireMessage>, NetError> {
    let mut len_header = [0u8; 4];

    let val = reader.read(&mut len_header[..1]).await?;
    if val == 0 {
        return Ok(None);
    }

    reader.read_exact(&mut len_header[1..]).await?;
    let len = u32::from_be_bytes(len_header);
    if len > MAX_FRAME as u32 {
        return Err(NetError::OversizedFrame);
    }

    let mut buf = vec![0u8; len as usize];
    reader.read_exact(&mut buf).await?;

    let msg = bincode::deserialize(&buf)?;
    Ok(Some(msg))
}

pub fn connect_and_spawn(target: SocketAddr, self_addr: SocketAddr, peer_book: PeerBook) {
    if target.eq(&self_addr) || peer_book.lock().unwrap().contains(&target) {
        return;
    }

    tokio::spawn(async move {
        let connect = TcpStream::connect(target).await;
        match connect {
            Ok(stream) => {
                if let Err(e) = run_peer(stream, target, self_addr, peer_book).await {
                    error!(target = %target, "peer task failed: {e:?}");
                }
            }
            Err(e) => error!("Not able to connect to {target}. Got error: {e}."),
        }
    });
}

pub fn spawn_peer(
    stream: TcpStream,
    remote_addr: SocketAddr,
    self_addr: SocketAddr,
    peer_book: PeerBook,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if let Err(e) = run_peer(stream, remote_addr, self_addr, peer_book).await {
            error!("Peer task failed: {e:?}.");
        }
    })
}

pub async fn run_peer(
    stream: TcpStream,
    remote_addr: SocketAddr,
    self_addr: SocketAddr,
    peer_book: PeerBook,
) -> Result<(), NetError> {
    let (mut read_half, mut write_half) = stream.into_split();
    let peer_addr;

    // Introduction (Handshake)
    // Introduce ourselves
    write_frame(
        &mut write_half,
        &Hello {
            listen_port: self_addr.port(),
            best_height: 0,
        },
    )
    .await?;

    // Accept their introduction, the first message must be a Hello
    let rf = read_frame(&mut read_half).await;
    let opt = rf?;
    match opt {
        Some(msg) => match msg {
            Hello {
                listen_port,
                best_height: _,
            } => {
                peer_addr = SocketAddr::new(remote_addr.ip(), listen_port);
            }
            _ => {
                error!("Got invalid first message.");
                return Err(NetError::InvalidMessage);
            }
        },
        None => {
            error!("The peer send nothing, terminating!");
            return Ok(());
        }
    }

    let snapshot = {
        let mut set = peer_book.lock().unwrap();
        if peer_addr.eq(&self_addr) || !set.insert(peer_addr) {
            //
            return Ok(());
        }
        set.iter()
            .copied()
            .filter(|&addr| addr.ne(&peer_addr))
            .collect::<Vec<_>>()
    };

    let res = run_peer_io(
        read_half, write_half, peer_addr, self_addr, snapshot, &peer_book,
    )
    .await;
    peer_book.lock().unwrap().remove(&peer_addr);

    res
}

async fn run_peer_io(
    mut read_half: OwnedReadHalf,
    mut write_half: OwnedWriteHalf,
    peer_addr: SocketAddr,
    self_addr: SocketAddr,
    snapshot: Vec<SocketAddr>,
    peer_book: &PeerBook,
) -> Result<(), NetError> {
    // Share currently known peers;
    write_frame(&mut write_half, &Peers(snapshot)).await?;

    let (sender, mut receiver) = mpsc::channel::<WireMessage>(100);

    let mut ticker = tokio::time::interval(Duration::from_secs(5));
    tokio::spawn(async move {
        loop {
            tokio::select! {
                opt = receiver.recv() => match opt {
                    Some(msg) => {
                        if let Err(e) = write_frame(&mut write_half, &msg).await {
                            error!(%peer_addr, "Write failed: {e:?}");
                            break;
                        }
                    }
                    None => return,
                },
                _ = ticker.tick() => {
                    let val = random_u64();
                    info!("Sending 'Ping'!! val:{val}");
                    if let Err(e) = write_frame(&mut write_half, &Ping(val)).await {
                        error!(%peer_addr, "Ping failed: {e:?}");
                        break;
                    }
                }
            }
        }
    });

    // Now keep listening to what the peer is saying.
    loop {
        let rf = read_frame(&mut read_half).await;

        match rf {
            Err(e) => {
                error!(
                    "{}",
                    format!("Something went wrong while reading the frame {:?}.", e)
                );
                break;
            }
            Ok(opt) => match opt {
                None => {
                    info!("Nothing to read, the read frame was empty!! Breaking out!");
                    break;
                }
                Some(msg) => match msg {
                    Peers(peers) => {
                        for peer in peers {
                            connect_and_spawn(peer, self_addr, Arc::clone(peer_book));
                        }
                    }
                    Ping(val) => {
                        info!("Got 'Ping'!! Sending 'Pong'!! val:{val}");
                        if sender.send(Pong(val)).await.is_err() {
                            break;
                        }
                    }
                    Pong(val) => {
                        info!("Got 'Pong'!! val:{val}")
                    }
                    _ => {
                        info!("Got some invalid Wire message")
                    }
                },
            },
        }
    }

    Ok(())
}

fn random_u64() -> u64 {
    rand::rng().random::<u64>()
}

// -----------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use super::*;
    use std::net::{Ipv4Addr, SocketAddrV4};
    use std::sync::Mutex;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn round_trips_messages() {
        let (mut client, mut server) = tokio::io::duplex(1024);

        let val1 = WireMessage::Hello {
            listen_port: 8000,
            best_height: 23,
        };
        let val2 = WireMessage::Peers(vec![SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::new(1, 1, 1, 1),
            8000,
        ))]);
        let val3 = WireMessage::Ping(1);
        let val4 = WireMessage::Pong(2);

        write_frame(&mut client, &val1).await.unwrap();
        write_frame(&mut client, &val2).await.unwrap();
        write_frame(&mut client, &val3).await.unwrap();
        write_frame(&mut client, &val4).await.unwrap();

        let mut got = read_frame(&mut server).await.unwrap();
        assert_eq!(
            got,
            Some(WireMessage::Hello {
                listen_port: 8000,
                best_height: 23
            })
        );

        got = read_frame(&mut server).await.unwrap();
        assert_eq!(
            got,
            Some(WireMessage::Peers(vec![SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::new(1, 1, 1, 1),
                8000
            ))]))
        );

        got = read_frame(&mut server).await.unwrap();
        assert_eq!(got, Some(WireMessage::Ping(1)));

        got = read_frame(&mut server).await.unwrap();
        assert_eq!(got, Some(WireMessage::Pong(2)));

        drop(client);

        got = read_frame(&mut server).await.unwrap();
        assert_eq!(got, None);
    }

    #[tokio::test]
    async fn test_peer() {
        let book: PeerBook = Arc::new(Mutex::new(HashSet::new()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = listener.local_addr().unwrap();

        let (client_res, accept_res) =
            tokio::join!(TcpStream::connect(server_addr), listener.accept(),);

        let mut client = client_res.unwrap();
        let (server_stream, client_addr) = accept_res.unwrap();

        let handle = spawn_peer(server_stream, client_addr, server_addr, Arc::clone(&book));

        // 1. Handshake (both sides send Hello).
        let client_listen_port = 9999;
        write_frame(
            &mut client,
            &Hello {
                listen_port: client_listen_port,
                best_height: 0,
            },
        )
        .await
        .unwrap();

        let server_hello = read_frame(&mut client).await.unwrap();
        assert_eq!(
            server_hello,
            Some(Hello {
                listen_port: server_addr.port(),
                best_height: 0,
            })
        );

        // 2. Peers arrives!!
        let peers_msg = read_frame(&mut client).await.unwrap();
        assert_eq!(peers_msg, Some(Peers(vec![])));

        let expected_peer_addr = SocketAddr::new(client_addr.ip(), client_listen_port);
        assert_ne!(client_addr.port(), client_listen_port);
        assert!(book.lock().unwrap().contains(&expected_peer_addr));

        // 3. Ping -> Pong (skip server's own immediate t=0 Ping if it arrives first).
        write_frame(&mut client, &Ping(7)).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match read_frame(&mut client).await.unwrap() {
                    Some(Pong(7)) => break,
                    Some(Ping(_)) => continue,
                    other => panic!("unexpected frame: {other:?}"),
                }
            }
        })
        .await
        .expect("timed out waiting for Pong(7)");

        // 4. Clean disconnect.
        drop(client);
        handle.await.unwrap();
        assert!(book.lock().unwrap().is_empty());
    }
}
