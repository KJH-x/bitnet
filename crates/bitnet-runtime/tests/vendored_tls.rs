#![cfg(all(target_os = "linux", feature = "vendored-openssl"))]

use openssl::{
    asn1::{Asn1Integer, Asn1Time},
    bn::BigNum,
    hash::MessageDigest,
    pkey::{PKey, Private},
    rsa::Rsa,
    ssl::{SslAcceptor, SslMethod},
    x509::{extension::SubjectAlternativeName, X509Name, X509},
};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

fn localhost_certificate() -> (PKey<Private>, X509) {
    let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
    let mut name = X509Name::builder().unwrap();
    name.append_entry_by_text("CN", "localhost").unwrap();
    let name = name.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    let serial = Asn1Integer::from_bn(&BigNum::from_u32(1).unwrap()).unwrap();
    cert.set_serial_number(&serial).unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(&name).unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(0).unwrap())
        .unwrap();
    cert.set_not_after(&Asn1Time::days_from_now(1).unwrap())
        .unwrap();
    cert.set_pubkey(&key).unwrap();
    let alternative_name = SubjectAlternativeName::new()
        .dns("localhost")
        .build(&cert.x509v3_context(None, None))
        .unwrap();
    cert.append_extension(alternative_name).unwrap();
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    (key, cert.build())
}

#[tokio::test]
async fn vendored_tls_verifies_root_and_hostname() {
    let (key, cert) = localhost_certificate();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut acceptor = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls()).unwrap();
    acceptor.set_certificate(&cert).unwrap();
    acceptor.set_private_key(&key).unwrap();
    let acceptor = acceptor.build();
    let server = thread::spawn(move || {
        for _ in 0..3 {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            if let Ok(mut tls) = acceptor.accept(stream) {
                let mut request = [0; 1024];
                if tls.read(&mut request).is_ok() {
                    tls.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .unwrap();
                }
            }
        }
    });

    let client = || {
        reqwest::Client::builder()
            .no_proxy()
            .resolve("localhost", ([127, 0, 0, 1], port).into())
            .timeout(Duration::from_secs(4))
    };
    let url = format!("https://localhost:{port}");
    let untrusted = client().build().unwrap();
    assert!(untrusted.get(&url).send().await.unwrap_err().is_connect());

    let trusted = client()
        .add_root_certificate(reqwest::Certificate::from_pem(&cert.to_pem().unwrap()).unwrap())
        .build()
        .unwrap();
    let response = trusted.get(url).send().await.unwrap();
    assert_eq!(response.text().await.unwrap(), "ok");
    assert!(trusted
        .get(format!("https://127.0.0.1:{port}"))
        .send()
        .await
        .unwrap_err()
        .is_connect());
    server.join().unwrap();
}
