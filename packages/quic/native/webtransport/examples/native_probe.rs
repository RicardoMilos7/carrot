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
