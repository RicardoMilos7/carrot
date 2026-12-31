//! Independent trusted TLS client for the Carrot provider example. No
//! certificate-validation bypass and no certificate pinning.
use bytes::Bytes;
use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, pem::PemObject},
};
use std::{error::Error, sync::Arc, time::Duration};
use web_transport_quinn::{Client, RecvStream, crypto, proto::ConnectRequest, quinn};

async fn collect(mut read: RecvStream) -> Result<Vec<u8>, Box<dyn Error + Send + Sync>> {
    let mut buffer = vec![0; 16384];
    let mut received = Vec::new();
    while let Some(n) = read.read(&mut buffer).await? {
        received.extend_from_slice(&buffer[..n]);
    }
    Ok(received)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 5 {
        panic!("native_probe CA.pem|untrusted URL ORIGIN accept|reject");
    }
    let mut store = RootCertStore::empty();
    if args[1] != "untrusted" {
        store.add(CertificateDer::from_pem_file(&args[1])?)?;
    }
    let mut tls = rustls::ClientConfig::builder_with_provider(crypto::default_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(store)
        .with_no_client_auth();
    tls.alpn_protocols = vec![web_transport_quinn::ALPN.as_bytes().to_vec()];
    let config: crypto::QuicClientConfig = tls.try_into()?;
    let endpoint = Client::from(quinn::ClientConfig::new(Arc::new(config)));
    if args[4] == "fleet" {
        let request = || {
            let mut options = ConnectRequest::new(url::Url::parse(&args[2]).unwrap());
            options.headers.insert("origin", args[3].parse().unwrap());
            options
        };
        let mut seats = Vec::new();
        for _ in 0..200 {
            seats.push(tokio::time::timeout(Duration::from_secs(10), endpoint.connect(request())).await??);
        }
        assert!(tokio::time::timeout(Duration::from_secs(5), endpoint.connect(request())).await?.is_err());
        println!("200 admitted and seat 201 refused");
        let mut traffic = tokio::task::JoinSet::new();
        for (seat, session) in seats.iter().cloned().enumerate() {
            traffic.spawn(async move {
                let started = std::time::Instant::now();
                let payload = Bytes::from(format!("seat-{seat}"));
                let (mut send, read) = session.open_bi().await.unwrap();
                send.write_all(&payload).await.unwrap();
                send.finish().unwrap();
                assert_eq!(collect(read).await.unwrap(), payload);
                // Datagram loss is allowed. Only an exact echo counts.
                for _ in 0..8 {
                    session.send_datagram(payload.clone()).unwrap();
                    if let Ok(received) =
                        tokio::time::timeout(Duration::from_millis(400), session.read_datagram()).await
                    {
                        assert_eq!(received.unwrap(), payload);
                        return started.elapsed();
                    }
                }
                panic!("no datagram echo for seat {seat}");
            });
        }
        let mut times = Vec::new();
        while let Some(time) = traffic.join_next().await {
            times.push(time?);
        }
        times.sort();
        println!("200 mixed echoes, p99 {:?}, max {:?}", times[197], times[199]);
        let released = seats.pop().unwrap();
        released.close(0, b"release seat");
        let replacement = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if let Ok(seat) = endpoint.connect(request()).await {
                    break seat;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await?;
        seats.push(replacement);
        assert!(tokio::time::timeout(Duration::from_secs(5), endpoint.connect(request())).await?.is_err());
        for seat in seats {
            seat.close(0, b"done");
        }
        println!("released seat readmitted, cap still enforced");
        return Ok(());
    }
    let mut options = ConnectRequest::new(url::Url::parse(&args[2])?);
    options.headers.insert("origin", args[3].parse()?);
    let result = tokio::time::timeout(Duration::from_secs(12), endpoint.connect(options)).await?;
    if args[4] == "reject" {
        assert!(result.is_err(), "unexpected admitted or untrusted connection");
        println!("correctly rejected");
        return Ok(());
    }
    let connection = result?;
    if args[4] == "hold" {
        println!("holding admitted session");
        tokio::time::sleep(Duration::from_secs(8)).await;
        connection.close(0, b"hold done");
        let _ = tokio::time::timeout(Duration::from_secs(3), connection.closed()).await;
        return Ok(());
    }
    let (mut send, read) = connection.open_bi().await?;
    let ordered: Vec<_> = (0..100_000u32).map(|i| ((i * 29 + 17) % 251) as u8).collect();
    let (sent, echoed) = tokio::join!(
        async {
            for piece in ordered.chunks(10000) {
                send.write_all(piece).await?;
            }
            send.finish()?;
            Ok::<(), Box<dyn Error + Send + Sync>>(())
        },
        collect(read)
    );
    sent?;
    assert_eq!(echoed?, ordered);
    let mut uni = connection.open_uni().await?;
    uni.write_all(b"native uni request").await?;
    uni.finish()?;
    let reply = collect(connection.accept_uni().await?).await?;
    assert_eq!(reply, b"native uni request");
    connection.send_datagram(Bytes::from_static(b"native datagram"))?;
    let packet = connection.read_datagram().await?;
    assert_eq!(&*packet, b"native datagram");
    connection.send_datagram(Bytes::from_static(b"open-bidi"))?;
    let (mut send, read) = connection.accept_bi().await?;
    send.write_all(b"native reply").await?;
    send.finish()?;
    assert_eq!(collect(read).await?, b"server ready:native reply");
    connection.close(0, b"native probe done");
    // The provider transfers graceful close to an async capsule task. Keep
    // the client runtime alive until that close completes rather than exiting
    // the entire process immediately and making the server wait idle timeout.
    let _ = tokio::time::timeout(Duration::from_secs(3), connection.closed()).await;
    println!("normally trusted TLS, 100000 ordered bytes, client/server bidi/uni, datagram, close passed");
    Ok(())
}
