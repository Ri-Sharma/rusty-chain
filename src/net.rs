use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddrV4};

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
}
