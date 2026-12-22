use crate::{dns_privacy::Preset, utils::network::NetworkManager};
use reqwest::{Client, ClientBuilder, header};
use std::time::Duration;

const MIME: &str = "application/dns-message";

/// Independent app connectivity check, never a claim about Mihomo's DNS route.
#[tauri::command]
pub async fn probe_dns_privacy(endpoint: String) -> &'static str {
    let Some(preset) = [Preset::Alibaba, Preset::Tencent, Preset::Google, Preset::Cloudflare]
        .into_iter()
        .find(|preset| preset.url() == endpoint)
    else {
        return "unsupported";
    };
    let Ok(client) = client_builder().https_only(true).build() else {
        return "network";
    };
    probe(client, preset.url()).await
}

fn client_builder() -> ClientBuilder {
    Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
}

fn failure(err: anyhow::Error) -> &'static str {
    for cause in err.chain() {
        if cause
            .downcast_ref::<reqwest::Error>()
            .is_some_and(reqwest::Error::is_timeout)
        {
            return "timeout";
        }
        if matches!(
            cause.downcast_ref::<rustls::Error>().or_else(|| {
                // io::Error::source skips the inner error itself.
                cause
                    .downcast_ref::<std::io::Error>()?
                    .get_ref()?
                    .downcast_ref::<rustls::Error>()
            }),
            Some(rustls::Error::InvalidCertificate(_))
        ) {
            return "certificate";
        }
    }
    "network"
}

async fn probe(client: Client, endpoint: &str) -> &'static str {
    let mut response = match client
        .post(endpoint)
        .header(header::ACCEPT, MIME)
        .header(header::CONTENT_TYPE, MIME)
        .body(QUERY)
        .send()
        .await
    {
        Ok(response) => response,
        Err(err) => return failure(err.into()),
    };
    if response.status() != reqwest::StatusCode::OK
        || !response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case(MIME))
    {
        return "invalid";
    }
    match NetworkManager::read_bounded_body(&mut response, u16::MAX as usize).await {
        Ok(Some(body)) if valid_answer(&body) => "ok",
        Ok(_) => "invalid",
        Err(err) => failure(err),
    }
}

// RFC 8484 recommends ID zero. The probe never includes a user-supplied name.
const QUERY: &[u8] = b"\0\0\x01\0\0\x01\0\0\0\0\0\0\x07example\x03com\0\0\x01\0\x01";

// Deliberately narrow: expect only IN A records at the exact question name.
// Reject unfamiliar compression references instead of following untrusted offsets.
fn valid_answer(packet: &[u8]) -> bool {
    if packet.len() < QUERY.len()
        || packet[..2] != QUERY[..2]
        || packet[2] & 0xfa != 0x80 // response, standard opcode, no truncation
        || packet[3] & 0x4f != 0 // reserved bit or DNS error
        || packet[4..6] != QUERY[4..6]
        || packet[8..12] != [0; 4]
        || !packet[12..QUERY.len()].eq_ignore_ascii_case(&QUERY[12..])
    {
        return false;
    }
    let count = u16::from_be_bytes([packet[6], packet[7]]);
    let name = &QUERY[12..QUERY.len() - 4];
    let mut rest = &packet[QUERY.len()..];
    for _ in 0..count {
        if let Some(data) = rest.strip_prefix(&[0xc0, 12]) {
            rest = data;
        } else if rest
            .get(..name.len())
            .is_some_and(|owner| owner.eq_ignore_ascii_case(name))
        {
            rest = &rest[name.len()..];
        } else {
            return false;
        }
        // Type, class, TTL, RDLENGTH, IPv4 address.
        if rest.len() < 14 || rest[..4] != [0, 1, 0, 1] || rest[8..10] != [0, 4] {
            return false;
        }
        rest = &rest[14..];
    }
    count > 0 && rest.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn certificate_errors_wrapped_by_the_tls_stream_are_distinct() {
        let error = rustls::Error::InvalidCertificate(rustls::CertificateError::Expired);
        let wrapped = std::io::Error::new(std::io::ErrorKind::InvalidData, error);
        assert_eq!(failure(wrapped.into()), "certificate");
    }

    #[test]
    fn requires_an_answer_for_the_requested_name_and_type() {
        let reply = b"\0\0\x81\x80\0\x01\0\x01\0\0\0\0\x07example\x03com\0\0\x01\0\x01\xc0\x0c\0\x01\0\x01\0\0\0\x30\0\x04\xc0\0\x02\x01";
        assert!(valid_answer(reply));
        for length in 0..reply.len() {
            assert!(!valid_answer(&reply[..length]));
        }
        for index in [0, 2, 3, 7, 13, 26, 30, 32, 34, 40] {
            let mut bad = *reply;
            bad[index] ^= if index == 2 { 0x80 } else { 1 };
            assert!(!valid_answer(&bad));
        }
    }

    #[tokio::test]
    async fn rejects_non_presets_and_explicit_routes() {
        for url in ["https://localhost/dns-query", "https://doh.pub/dns-query#proxy"] {
            assert_eq!(probe_dns_privacy(url.into()).await, "unsupported");
        }
    }

    #[tokio::test]
    async fn redirects_and_html_are_not_dns_answers() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for headers in ["302 Found\r\nLocation: /other", "200 OK\r\nContent-Type: text/html"] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/dns-query", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(QUERY) {
                    assert!(request.len() < 4096);
                    assert_ne!(socket.read_buf(&mut request).await.unwrap(), 0);
                }
                assert!(request.starts_with(b"POST /dns-query "));
                socket
                    .write_all(format!("HTTP/1.1 {headers}\r\nContent-Length: 0\r\n\r\n").as_bytes())
                    .await
                    .unwrap();
            });
            let client = client_builder().no_proxy().build().unwrap();
            assert_eq!(probe(client, &url).await, "invalid");
            server.await.unwrap();
        }
    }
}
