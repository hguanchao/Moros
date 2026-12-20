use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use moros_core::session::{
    ImageFileError, ImageUrlError, ImageUrlLookup, ImageUrlOptions, is_blocked_address,
    prepare_image_url, prepare_image_url_with_options,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

struct TestReply {
    status: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    delay: Option<Duration>,
    omit_content_length: bool,
}

impl TestReply {
    fn new(status: &'static str, headers: &[(&str, &str)], body: &[u8]) -> Self {
        Self {
            status,
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            body: body.to_vec(),
            delay: None,
            omit_content_length: false,
        }
    }

    fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = Some(delay);
        self
    }

    fn without_content_length(mut self) -> Self {
        self.omit_content_length = true;
        self
    }
}

type Handler = Arc<dyn Fn(usize, &str) -> TestReply + Send + Sync>;

async fn spawn_server<F>(handler: F) -> (SocketAddr, Arc<AtomicUsize>)
where
    F: Fn(usize, &str) -> TestReply + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let handler: Handler = Arc::new(handler);
    let hits_for_task = Arc::clone(&hits);
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let hit = hits_for_task.fetch_add(1, Ordering::SeqCst);
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                serve_connection(stream, hit, handler).await;
            });
        }
    });
    (address, hits)
}

async fn serve_connection(mut stream: TcpStream, hit: usize, handler: Handler) {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => {
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => return,
        }
    }

    let head = String::from_utf8_lossy(&request);
    let path = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");
    let reply = handler(hit, path);
    if let Some(delay) = reply.delay {
        tokio::time::sleep(delay).await;
    }

    let mut response = format!("HTTP/1.1 {}\r\nConnection: close\r\n", reply.status);
    let has_length = reply
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-length"));
    for (name, value) in &reply.headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    if !reply.omit_content_length && !has_length {
        response.push_str(&format!("Content-Length: {}\r\n", reply.body.len()));
    }
    response.push_str("\r\n");
    if stream.write_all(response.as_bytes()).await.is_err() {
        return;
    }
    let _ = stream.write_all(&reply.body).await;
    let _ = stream.shutdown().await;
}

fn lookup_ips(addresses: &[&str]) -> ImageUrlLookup {
    let addresses: Arc<Vec<IpAddr>> = Arc::new(
        addresses
            .iter()
            .map(|address| address.parse::<IpAddr>().unwrap())
            .collect(),
    );
    Arc::new(move |_host: String| {
        let addresses = Arc::clone(&addresses);
        Box::pin(async move { Ok(addresses.as_ref().clone()) })
            as Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, String>> + Send>>
    })
}

fn options_with(server: SocketAddr, lookup: ImageUrlLookup) -> ImageUrlOptions {
    let mut options = ImageUrlOptions {
        lookup: Some(lookup),
        ..ImageUrlOptions::default()
    };
    options
        .resolve_overrides
        .insert("example.com".to_owned(), server);
    options
}

fn test_url(server: SocketAddr, path: &str) -> String {
    format!("http://example.com:{}{path}", server.port())
}

fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0_u8; 24];
    bytes[..8].copy_from_slice(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    bytes[8..12].copy_from_slice(&13_u32.to_be_bytes());
    bytes[12..16].copy_from_slice(b"IHDR");
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes[20..24].copy_from_slice(&height.to_be_bytes());
    bytes
}

#[tokio::test]
async fn rejects_invalid_or_blocked_urls_before_network() {
    let too_long = format!("https://example.com/{}", "a".repeat(4096));
    assert_eq!(
        prepare_image_url(&too_long).await.unwrap_err().to_string(),
        "Image URL is too long"
    );
    assert!(matches!(
        prepare_image_url("not a url").await,
        Err(ImageUrlError::InvalidUrl)
    ));
    assert_eq!(
        prepare_image_url("file:///etc/passwd")
            .await
            .unwrap_err()
            .to_string(),
        "Unsupported image URL protocol: file"
    );
    assert_eq!(
        prepare_image_url("https://user:pass@example.com/a.png")
            .await
            .unwrap_err()
            .to_string(),
        "Image URL must not contain credentials"
    );
    assert_eq!(
        prepare_image_url("http://127.0.0.1/a.png")
            .await
            .unwrap_err()
            .to_string(),
        "Image URL host resolves to a private or reserved address: 127.0.0.1"
    );
    assert_eq!(
        prepare_image_url("http://[::1]:8080/a.png")
            .await
            .unwrap_err()
            .to_string(),
        "Image URL host resolves to a private or reserved address: ::1"
    );
    assert!(is_blocked_address("192.0.2.1"));
    assert!(!is_blocked_address("93.184.216.34"));
}

#[tokio::test]
async fn downloads_relative_redirect_and_prepares_image() {
    let image = png_header(32, 16);
    let image_for_handler = image.clone();
    let (server, hits) = spawn_server(move |_, path| match path {
        "/start" => TestReply::new("302 Found", &[("Location", "/cat.png")], &[]),
        "/cat.png" => TestReply::new(
            "200 OK",
            &[("Content-Type", "image/png; charset=binary")],
            &image_for_handler,
        ),
        "/octet" => TestReply::new(
            "200 OK",
            &[("Content-Type", "application/octet-stream")],
            &image_for_handler,
        ),
        _ => TestReply::new("404 Not Found", &[], &[]),
    })
    .await;

    let options = options_with(server, lookup_ips(&["93.184.216.34"]));
    let requested = test_url(server, "/start");
    let result = prepare_image_url_with_options(&requested, options.clone())
        .await
        .unwrap();
    assert_eq!(
        result.source_url.as_deref(),
        Some(test_url(server, "/cat.png").as_str()),
        "sourceUrl 记录重定向后的最终规范化 URL"
    );
    assert_eq!((result.width, result.height), (32, 16));
    assert!(!result.data.is_empty());
    assert_eq!(hits.load(Ordering::SeqCst), 2);

    let octet_url = test_url(server, "/octet");
    let octet = prepare_image_url_with_options(&octet_url, options)
        .await
        .unwrap();
    assert_eq!(octet.source_url.as_deref(), Some(octet_url.as_str()));
    assert_eq!((octet.width, octet.height), (32, 16));
    assert_eq!(hits.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn revalidates_redirect_targets_and_blocks_private_or_file_urls() {
    let (server, hits) = spawn_server(|_, path| match path {
        "/private" => TestReply::new(
            "302 Found",
            &[("Location", "http://127.0.0.1:9/secret.png")],
            &[],
        ),
        "/file" => TestReply::new("302 Found", &[("Location", "file:///etc/passwd")], &[]),
        _ => TestReply::new("404 Not Found", &[], &[]),
    })
    .await;
    let options = options_with(server, lookup_ips(&["93.184.216.34"]));

    let error = prepare_image_url_with_options(&test_url(server, "/private"), options.clone())
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Image URL host resolves to a private or reserved address: 127.0.0.1"
    );

    let error = prepare_image_url_with_options(&test_url(server, "/file"), options)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "Unsupported image URL protocol: file");
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn stops_redirect_loops_after_configured_budget() {
    let (server, hits) =
        spawn_server(|_, _| TestReply::new("302 Found", &[("Location", "/loop")], &[])).await;
    let mut options = options_with(server, lookup_ips(&["93.184.216.34"]));
    options.max_redirects = Some(2);

    let error = prepare_image_url_with_options(&test_url(server, "/start"), options)
        .await
        .unwrap_err();
    assert!(matches!(error, ImageUrlError::TooManyRedirects { .. }));
    assert_eq!(
        error.to_string(),
        format!(
            "Too many redirects while fetching the image: example.com:{}",
            server.port()
        )
    );
    assert_eq!(hits.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn rejects_html_http_errors_redirect_without_location_and_empty_bodies() {
    let (server, _) = spawn_server(|_, path| match path {
        "/html" => TestReply::new(
            "200 OK",
            &[("Content-Type", "Text/HTML; charset=utf-8")],
            b"<html></html>",
        ),
        "/missing" => TestReply::new(
            "404 Not Found",
            &[("Content-Type", "text/plain")],
            b"missing",
        ),
        "/no-location" => TestReply::new("302 Found", &[], &[]),
        "/empty-204" => TestReply::new("204 No Content", &[("Content-Type", "image/png")], &[]),
        "/empty-200" => TestReply::new("200 OK", &[("Content-Type", "image/png")], &[]),
        _ => TestReply::new("404 Not Found", &[], &[]),
    })
    .await;
    let options = options_with(server, lookup_ips(&["93.184.216.34"]));
    let host = format!("example.com:{}", server.port());

    let html = prepare_image_url_with_options(&test_url(server, "/html"), options.clone())
        .await
        .unwrap_err();
    assert_eq!(
        html.to_string(),
        format!("Image URL returned text/html, not an image: {host}")
    );

    let missing = prepare_image_url_with_options(&test_url(server, "/missing"), options.clone())
        .await
        .unwrap_err();
    assert_eq!(
        missing.to_string(),
        format!("Image URL returned HTTP 404: {host}")
    );

    let no_location =
        prepare_image_url_with_options(&test_url(server, "/no-location"), options.clone())
            .await
            .unwrap_err();
    assert_eq!(
        no_location.to_string(),
        format!("Image URL redirected without a location: {host}")
    );

    let empty_204 =
        prepare_image_url_with_options(&test_url(server, "/empty-204"), options.clone())
            .await
            .unwrap_err();
    assert_eq!(
        empty_204.to_string(),
        format!("Image URL returned an empty body: {host}")
    );

    let empty_200 = prepare_image_url_with_options(&test_url(server, "/empty-200"), options)
        .await
        .unwrap_err();
    assert!(matches!(
        empty_200,
        ImageUrlError::Image(ImageFileError::UnsupportedOrCorrupt)
    ));
}

#[tokio::test]
async fn enforces_declared_and_streamed_byte_limits() {
    let png = png_header(32, 16);
    let png_for_handler = png.clone();
    let (server, _) = spawn_server(move |_, path| match path {
        "/declared" => TestReply::new(
            "200 OK",
            &[("Content-Type", "image/png"), ("Content-Length", "20")],
            &[0_u8; 20],
        ),
        "/default-large" => TestReply::new(
            "200 OK",
            &[("Content-Type", "image/png"), ("Content-Length", "9437184")],
            &[],
        ),
        "/streamed" => TestReply::new("200 OK", &[("Content-Type", "image/png")], &[0_u8; 11])
            .without_content_length(),
        "/exact" => TestReply::new("200 OK", &[("Content-Type", "image/png")], &png_for_handler),
        _ => TestReply::new("404 Not Found", &[], &[]),
    })
    .await;
    let host = format!("example.com:{}", server.port());

    let mut limited = options_with(server, lookup_ips(&["93.184.216.34"]));
    limited.max_bytes = Some(10);
    let declared = prepare_image_url_with_options(&test_url(server, "/declared"), limited.clone())
        .await
        .unwrap_err();
    assert_eq!(
        declared.to_string(),
        format!("Image at {host} is 20 B; the maximum is 10 B")
    );
    let streamed = prepare_image_url_with_options(&test_url(server, "/streamed"), limited)
        .await
        .unwrap_err();
    assert_eq!(
        streamed.to_string(),
        format!("Image at {host} is larger than 10 B; the maximum is 10 B")
    );

    let default_large = prepare_image_url_with_options(
        &test_url(server, "/default-large"),
        options_with(server, lookup_ips(&["93.184.216.34"])),
    )
    .await
    .unwrap_err();
    assert_eq!(
        default_large.to_string(),
        format!("Image at {host} is 9.0 MB; the maximum is 8.0 MB")
    );

    let mut exact_options = options_with(server, lookup_ips(&["93.184.216.34"]));
    exact_options.max_bytes = Some(png.len());
    let exact = prepare_image_url_with_options(&test_url(server, "/exact"), exact_options)
        .await
        .unwrap();
    assert_eq!((exact.width, exact.height), (32, 16));
}

#[tokio::test]
async fn times_out_hanging_fetch_and_honors_cancellation() {
    let (server, hits) = spawn_server(|_, _| {
        TestReply::new("200 OK", &[("Content-Type", "image/png")], &[])
            .with_delay(Duration::from_secs(2))
    })
    .await;
    let host = format!("example.com:{}", server.port());

    let mut timed = options_with(server, lookup_ips(&["93.184.216.34"]));
    timed.timeout_ms = Some(40);
    let start = Instant::now();
    let error = prepare_image_url_with_options(&test_url(server, "/slow.png"), timed)
        .await
        .unwrap_err();
    assert!(matches!(error, ImageUrlError::TimedOut { .. }));
    assert_eq!(
        error.to_string(),
        format!("Timed out fetching the image: {host}")
    );
    assert!(start.elapsed() < Duration::from_secs(1));
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    let token = CancellationToken::new();
    let mut cancelled_options = options_with(server, lookup_ips(&["93.184.216.34"]));
    cancelled_options.cancel = Some(token.clone());
    cancelled_options.timeout_ms = Some(5_000);
    let cancel = tokio::spawn({
        let token = token.clone();
        async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            token.cancel();
        }
    });
    let error = prepare_image_url_with_options(&test_url(server, "/slow.png"), cancelled_options)
        .await
        .unwrap_err();
    assert!(matches!(error, ImageUrlError::Cancelled));
    assert_eq!(error.to_string(), "Image URL fetch cancelled");
    cancel.await.unwrap();
}

#[tokio::test]
async fn rejects_lookup_failures_empty_or_mixed_private_answers() {
    let server = SocketAddr::from(([127, 0, 0, 1], 9));
    let failing: ImageUrlLookup =
        Arc::new(|_| Box::pin(async { Err::<Vec<IpAddr>, String>("dns boom".to_owned()) }));
    let mut options = options_with(server, failing);
    let error = prepare_image_url_with_options("https://example.com/a.png", options.clone())
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Could not resolve image URL host: example.com"
    );

    options.lookup = Some(lookup_ips(&[]));
    let error = prepare_image_url_with_options("https://example.com/a.png", options.clone())
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Could not resolve image URL host: example.com"
    );

    options.lookup = Some(lookup_ips(&["93.184.216.34", "10.0.0.1"]));
    let error = prepare_image_url_with_options("https://example.com/a.png", options)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Image URL host resolves to a private or reserved address: example.com"
    );
}

#[tokio::test]
async fn lookup_is_called_once_per_hop_and_timeout_covers_lookup() {
    let image = png_header(32, 16);
    let image_for_handler = image.clone();
    let (server, _) = spawn_server(move |_, path| match path {
        "/start" => TestReply::new("302 Found", &[("Location", "/final.png")], &[]),
        "/final.png" => TestReply::new(
            "200 OK",
            &[("Content-Type", "image/png")],
            &image_for_handler,
        ),
        _ => TestReply::new("404 Not Found", &[], &[]),
    })
    .await;

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_in_lookup = Arc::clone(&calls);
    let lookup: ImageUrlLookup = Arc::new(move |_host: String| {
        calls_in_lookup.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(vec!["93.184.216.34".parse::<IpAddr>().unwrap()]) })
            as Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, String>> + Send>>
    });
    let result =
        prepare_image_url_with_options(&test_url(server, "/start"), options_with(server, lookup))
            .await
            .unwrap();
    assert_eq!((result.width, result.height), (32, 16));
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let slow: ImageUrlLookup = Arc::new(|_| {
        Box::pin(async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            Ok(vec!["93.184.216.34".parse::<IpAddr>().unwrap()])
        }) as Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, String>> + Send>>
    });
    let mut slow_options = options_with(server, slow);
    slow_options.timeout_ms = Some(40);
    let host = format!("example.com:{}", server.port());
    let error = prepare_image_url_with_options(&test_url(server, "/start"), slow_options)
        .await
        .unwrap_err();
    assert!(matches!(error, ImageUrlError::TimedOut { .. }));
    assert_eq!(
        error.to_string(),
        format!("Timed out fetching the image: {host}")
    );
}
