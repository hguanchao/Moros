//! 远程图片 URL 守卫抓取（对应原 `session/image-url.ts`）。
//!
//! 把用户给出的 http(s) 图片地址转换成与本地图片相同的 `SessionImageInput`：
//! 限制 URL 长度、协议与凭据，解析并校验全部 DNS 地址为公网地址，逐跳重验重定向，
//! 拒绝 HTML/文本响应，按 Content-Length 与流式读取双重限制 8 MiB，并施加总超时/取消。
//! 连接时把已校验的 IP 固定给 reqwest，避免校验与连接之间发生 DNS rebinding。

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::{ACCEPT, CONTENT_LENGTH, CONTENT_TYPE, LOCATION};
use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode, Url};
use tokio_util::sync::CancellationToken;

use super::image_file::{ImageFileError, SessionImageInput, prepare_image_buffer};
use crate::llm::image_limits::{MAX_IMAGE_BYTES, format_image_bytes};

const MAX_IMAGE_URL_LENGTH: usize = 4096;
const DEFAULT_MAX_REDIRECTS: usize = 3;
const DEFAULT_TIMEOUT_MS: u64 = 10_000;

/// 测试或宿主可注入的主机名解析器：返回该主机名解析出的全部 IP 地址。
pub type ImageUrlLookup = Arc<
    dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, String>> + Send>>
        + Send
        + Sync,
>;

/// `prepare_image_url` 的可选覆盖项；默认值为 8 MiB、最多 3 跳重定向、10 秒总超时。
#[derive(Clone, Default)]
pub struct ImageUrlOptions {
    pub lookup: Option<ImageUrlLookup>,
    pub max_bytes: Option<usize>,
    pub max_redirects: Option<usize>,
    pub timeout_ms: Option<u64>,
    pub cancel: Option<CancellationToken>,
    /// 测试用：把域名映射到指定 `SocketAddr`（在已校验 IP 固定之后应用，不改变生产行为）。
    #[doc(hidden)]
    pub resolve_overrides: HashMap<String, SocketAddr>,
}

impl fmt::Debug for ImageUrlOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ImageUrlOptions")
            .field("has_lookup", &self.lookup.is_some())
            .field("max_bytes", &self.max_bytes)
            .field("max_redirects", &self.max_redirects)
            .field("timeout_ms", &self.timeout_ms)
            .field("has_cancel", &self.cancel.is_some())
            .field("resolve_overrides", &self.resolve_overrides)
            .finish()
    }
}

/// 图片 URL 抓取失败的原因；错误信息只包含主机与状态，不回显完整 URL 或凭据。
#[derive(Debug)]
pub enum ImageUrlError {
    TooLong,
    InvalidUrl,
    UnsupportedProtocol(String),
    Credentials,
    NoHost,
    CouldNotResolve {
        host: String,
    },
    BlockedAddress {
        host: String,
    },
    TimedOut {
        host: String,
    },
    Cancelled,
    RedirectWithoutLocation {
        host: String,
    },
    TooManyRedirects {
        host: String,
    },
    HttpStatus {
        host: String,
        status: u16,
    },
    NotImage {
        host: String,
        content_type: String,
    },
    DeclaredTooLarge {
        host: String,
        declared: usize,
        max_bytes: usize,
    },
    EmptyBody {
        host: String,
    },
    StreamTooLarge {
        host: String,
        max_bytes: usize,
    },
    Fetch {
        host: String,
        source: reqwest::Error,
    },
    Client {
        message: String,
    },
    Image(ImageFileError),
}

impl fmt::Display for ImageUrlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => formatter.write_str("Image URL is too long"),
            Self::InvalidUrl => formatter.write_str("Invalid image URL"),
            Self::UnsupportedProtocol(protocol) => {
                write!(formatter, "Unsupported image URL protocol: {protocol}")
            }
            Self::Credentials => formatter.write_str("Image URL must not contain credentials"),
            Self::NoHost => formatter.write_str("Image URL has no host"),
            Self::CouldNotResolve { host } => {
                write!(formatter, "Could not resolve image URL host: {host}")
            }
            Self::BlockedAddress { host } => write!(
                formatter,
                "Image URL host resolves to a private or reserved address: {host}"
            ),
            Self::TimedOut { host } => {
                write!(formatter, "Timed out fetching the image: {host}")
            }
            Self::Cancelled => formatter.write_str("Image URL fetch cancelled"),
            Self::RedirectWithoutLocation { host } => {
                write!(formatter, "Image URL redirected without a location: {host}")
            }
            Self::TooManyRedirects { host } => {
                write!(
                    formatter,
                    "Too many redirects while fetching the image: {host}"
                )
            }
            Self::HttpStatus { host, status } => {
                write!(formatter, "Image URL returned HTTP {status}: {host}")
            }
            Self::NotImage { host, content_type } => {
                write!(
                    formatter,
                    "Image URL returned {content_type}, not an image: {host}"
                )
            }
            Self::DeclaredTooLarge {
                host,
                declared,
                max_bytes,
            } => write!(
                formatter,
                "Image at {host} is {}; the maximum is {}",
                format_image_bytes(*declared),
                format_image_bytes(*max_bytes)
            ),
            Self::EmptyBody { host } => {
                write!(formatter, "Image URL returned an empty body: {host}")
            }
            Self::StreamTooLarge { host, max_bytes } => write!(
                formatter,
                "Image at {host} is larger than {}; the maximum is {}",
                format_image_bytes(*max_bytes),
                format_image_bytes(*max_bytes)
            ),
            Self::Fetch { host, .. } => {
                write!(formatter, "Failed to fetch the image from {host}")
            }
            Self::Client { message } => {
                write!(
                    formatter,
                    "Failed to create the image HTTP client: {message}"
                )
            }
            Self::Image(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ImageUrlError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Fetch { source, .. } => Some(source),
            Self::Image(error) => Some(error),
            _ => None,
        }
    }
}

impl From<ImageFileError> for ImageUrlError {
    fn from(error: ImageFileError) -> Self {
        Self::Image(error)
    }
}

/// 抓取远程图片并转成 `SessionImageInput`，使用默认限制。
pub async fn prepare_image_url(value: &str) -> Result<SessionImageInput, ImageUrlError> {
    prepare_image_url_with_options(value, ImageUrlOptions::default()).await
}

/// 抓取远程图片并转成 `SessionImageInput`，可注入解析器与覆盖超时、大小、跳数、取消。
pub async fn prepare_image_url_with_options(
    value: &str,
    options: ImageUrlOptions,
) -> Result<SessionImageInput, ImageUrlError> {
    let timeout_ms = options.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    let cancel = options.cancel.clone();
    let current_host = Arc::new(Mutex::new(String::new()));
    let work = prepare_inner(value, &options, &current_host);
    tokio::pin!(work);
    tokio::select! {
        biased;
        _ = wait_for_cancel(cancel) => Err(ImageUrlError::Cancelled),
        _ = tokio::time::sleep(Duration::from_millis(timeout_ms)) => {
            let host = current_host
                .lock()
                .map(|value| value.clone())
                .unwrap_or_default();
            Err(ImageUrlError::TimedOut { host })
        }
        result = &mut work => result,
    }
}

async fn wait_for_cancel(cancel: Option<CancellationToken>) {
    match cancel {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

async fn prepare_inner(
    value: &str,
    options: &ImageUrlOptions,
    current_host: &Mutex<String>,
) -> Result<SessionImageInput, ImageUrlError> {
    let lookup = options.lookup.as_ref();
    let max_bytes = options.max_bytes.unwrap_or(MAX_IMAGE_BYTES);
    let max_redirects = options.max_redirects.unwrap_or(DEFAULT_MAX_REDIRECTS);
    let mut target = resolve_target(value, lookup, Some(current_host)).await?;
    let mut hop = 0usize;

    loop {
        let client = build_client(&target.host, &target.addresses, &options.resolve_overrides)?;
        let host = format_url_host(&target.url);
        let mut response = client
            .get(target.url.clone())
            .header(ACCEPT, "image/*")
            .send()
            .await
            .map_err(|source| ImageUrlError::Fetch {
                host: host.clone(),
                source,
            })?;
        let status = response.status();

        if is_redirect(status) {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            drop(response);
            let Some(location) = location else {
                return Err(ImageUrlError::RedirectWithoutLocation { host });
            };
            if hop == max_redirects {
                return Err(ImageUrlError::TooManyRedirects { host });
            }
            let next = target
                .url
                .join(&location)
                .map_err(|_| ImageUrlError::InvalidUrl)?;
            target = resolve_target(next.as_str(), lookup, Some(current_host)).await?;
            hop += 1;
            continue;
        }

        if !status.is_success() {
            drop(response);
            return Err(ImageUrlError::HttpStatus {
                host,
                status: status.as_u16(),
            });
        }

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if content_type.starts_with("text/") || content_type.contains("html") {
            let content_type = content_type.split(';').next().unwrap_or("").to_owned();
            return Err(ImageUrlError::NotImage { host, content_type });
        }

        if matches!(status.as_u16(), 204 | 205) {
            return Err(ImageUrlError::EmptyBody { host });
        }

        let declared = response
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok());
        if let Some(declared) = declared.filter(|value| *value > max_bytes as u64) {
            let declared = usize::try_from(declared).unwrap_or(usize::MAX);
            return Err(ImageUrlError::DeclaredTooLarge {
                host,
                declared,
                max_bytes,
            });
        }
        let mut body = Vec::with_capacity(
            declared
                .map(|value| value.min(max_bytes as u64) as usize)
                .unwrap_or(0),
        );
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if chunk.len() > max_bytes - body.len() {
                        return Err(ImageUrlError::StreamTooLarge { host, max_bytes });
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(source) => return Err(ImageUrlError::Fetch { host, source }),
            }
        }

        let mut image = prepare_image_buffer(&body)?;
        image.source_url = Some(target.url.to_string());
        return Ok(image);
    }
}

struct ResolvedTarget {
    url: Url,
    host: String,
    addresses: Vec<IpAddr>,
}

async fn resolve_target(
    value: &str,
    lookup: Option<&ImageUrlLookup>,
    current_host: Option<&Mutex<String>>,
) -> Result<ResolvedTarget, ImageUrlError> {
    let url = parse_fetchable_url(value)?;
    let host = dns_host(&url)?.to_owned();
    if let Some(current_host) = current_host
        && let Ok(mut slot) = current_host.lock()
    {
        *slot = format_url_host(&url);
    }

    let addresses = match host.parse::<IpAddr>() {
        Ok(address) => vec![address],
        Err(_) => {
            let resolved = match lookup {
                Some(lookup) => lookup(host.clone()).await,
                None => default_lookup(&host).await,
            }
            .map_err(|_| ImageUrlError::CouldNotResolve { host: host.clone() })?;
            if resolved.is_empty() {
                return Err(ImageUrlError::CouldNotResolve { host });
            }
            resolved
        }
    };
    if addresses.iter().any(|address| is_blocked_ip(*address)) {
        return Err(ImageUrlError::BlockedAddress { host });
    }
    Ok(ResolvedTarget {
        url,
        host,
        addresses,
    })
}

fn parse_fetchable_url(value: &str) -> Result<Url, ImageUrlError> {
    if value.encode_utf16().count() > MAX_IMAGE_URL_LENGTH {
        return Err(ImageUrlError::TooLong);
    }
    let url = Url::parse(value).map_err(|_| ImageUrlError::InvalidUrl)?;
    if !url.scheme().eq_ignore_ascii_case("http") && !url.scheme().eq_ignore_ascii_case("https") {
        return Err(ImageUrlError::UnsupportedProtocol(
            url.scheme().to_ascii_lowercase(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some_and(|password| !password.is_empty()) {
        return Err(ImageUrlError::Credentials);
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(ImageUrlError::NoHost);
    }
    Ok(url)
}

fn dns_host(url: &Url) -> Result<&str, ImageUrlError> {
    let host = url.host_str().ok_or(ImageUrlError::NoHost)?;
    let host = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host);
    if host.is_empty() {
        Err(ImageUrlError::NoHost)
    } else {
        Ok(host)
    }
}

fn format_url_host(url: &Url) -> String {
    let raw = url.host_str().unwrap_or_default();
    let mut host = if raw.contains(':') && !raw.starts_with('[') {
        format!("[{raw}]")
    } else {
        raw.to_owned()
    };
    if let Some(port) = url.port() {
        host.push(':');
        host.push_str(&port.to_string());
    }
    host
}

async fn default_lookup(hostname: &str) -> Result<Vec<IpAddr>, String> {
    let addresses = tokio::net::lookup_host((hostname, 80))
        .await
        .map_err(|error| error.to_string())?;
    Ok(addresses.map(|address| address.ip()).collect())
}

fn build_client(
    host: &str,
    addresses: &[IpAddr],
    overrides: &HashMap<String, SocketAddr>,
) -> Result<Client, ImageUrlError> {
    let mut builder = Client::builder().redirect(Policy::none()).no_proxy();
    if host.parse::<IpAddr>().is_err() {
        let pinned: Vec<SocketAddr> = addresses
            .iter()
            .map(|address| SocketAddr::new(*address, 0))
            .collect();
        builder = builder.resolve_to_addrs(host, &pinned);
    }
    for (domain, address) in overrides {
        builder = builder.resolve(domain, *address);
    }
    builder.build().map_err(|error| ImageUrlError::Client {
        message: error.to_string(),
    })
}

fn is_redirect(status: StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

/// 判断字符串形式的 IP 是否属于不可访问的公网地址；非 IP 字符串 fail-closed 返回 `true`。
pub fn is_blocked_address(address: &str) -> bool {
    match address.parse::<IpAddr>() {
        Ok(ip) => is_blocked_ip(ip),
        Err(_) => true,
    }
}

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_blocked_ipv4(ip),
        IpAddr::V6(ip) => is_blocked_ipv6(ip),
    }
}

fn is_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 0)
        || (a == 192 && b == 168)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224
}

fn is_blocked_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_blocked_ipv4(mapped);
    }
    let segments = ip.segments();
    if segments[..6] == [0, 0, 0, 0, 0, 0] {
        let compatible = Ipv4Addr::new(
            (segments[6] >> 8) as u8,
            segments[6] as u8,
            (segments[7] >> 8) as u8,
            segments[7] as u8,
        );
        return is_blocked_ipv4(compatible);
    }
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (segments[0] & 0xfe00) == 0xfc00
        || (segments[0] & 0xffc0) == 0xfe80
        || (segments[0] == 0x2001 && segments[1] == 0x0db8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_addresses_match_typescript_policy_and_cover_expanded_ipv6() {
        let blocked = [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "192.0.1.1",
            "192.0.2.1",
            "169.254.169.254",
            "0.0.0.0",
            "100.64.0.1",
            "100.127.255.255",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "::1",
            "::",
            "0:0:0:0:0:0:0:1",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:7f00:1",
            "::127.0.0.1",
            "2001:db8::1",
            "not-an-ip",
            "localhost",
        ];
        for address in blocked {
            assert!(is_blocked_address(address), "expected blocked: {address}");
        }

        let public = [
            "8.8.8.8",
            "1.1.1.1",
            "93.184.216.34",
            "172.32.0.1",
            "2606:4700::1111",
            "2001:4860:4860::8888",
        ];
        for address in public {
            assert!(!is_blocked_address(address), "expected public: {address}");
        }
    }

    #[test]
    fn url_validation_rejects_length_protocol_credentials_and_missing_host() {
        let too_long = "a".repeat(MAX_IMAGE_URL_LENGTH + 1);
        assert!(matches!(
            parse_fetchable_url(&too_long),
            Err(ImageUrlError::TooLong)
        ));
        assert!(matches!(
            parse_fetchable_url("not a url"),
            Err(ImageUrlError::InvalidUrl)
        ));
        assert!(matches!(
            parse_fetchable_url("file:///etc/passwd"),
            Err(ImageUrlError::UnsupportedProtocol(protocol)) if protocol == "file"
        ));
        assert!(matches!(
            parse_fetchable_url("https://user:secret@example.com/a.png"),
            Err(ImageUrlError::Credentials)
        ));
        assert!(parse_fetchable_url("https://example.com/a.png").is_ok());

        let with_port = Url::parse("https://example.com:8443/a.png").unwrap();
        assert_eq!(format_url_host(&with_port), "example.com:8443");
        assert_eq!(dns_host(&with_port).unwrap(), "example.com");

        let ipv6 = Url::parse("http://[::1]:8080/a.png").unwrap();
        assert_eq!(format_url_host(&ipv6), "[::1]:8080");
        assert_eq!(dns_host(&ipv6).unwrap(), "::1");
    }
}
