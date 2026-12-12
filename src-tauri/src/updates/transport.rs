use super::catalog::{valid_repo, Result, MAX_MANIFEST};
use reqwest::redirect::Policy;
use std::time::Duration;

const CHECK: &str = "检查更新失败，请检查网络后重试";
const MISSING: &str = "未找到更新清单，请稍后重试";
const ERROR: &str = "下载更新失败，请检查网络后重试";
const SIZE: &str = "更新文件大小不符";

fn allowed(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "github-releases.githubusercontent.com"
            )
        )
}

// Only the exact empty-repository redirect counts as no public release.
// Other 404s (including missing release assets) remain visible errors.
fn no_release(repo: &str, status: reqwest::StatusCode, location: Option<&str>) -> bool {
    status == reqwest::StatusCode::FOUND
        && location == Some(format!("https://github.com/{repo}/releases").as_str())
}

#[cfg(target_os = "macos")]
fn unpublished_mac_feed(
    repo: &str,
    name: &str,
    missing: &str,
    status: reqwest::StatusCode,
    location: Option<&str>,
) -> bool {
    if status != reqwest::StatusCode::FOUND {
        return false;
    }
    let releases = format!("https://github.com/{repo}/releases");
    let Some(tag) = location.and_then(|s| s.strip_prefix(&format!("{releases}/tag/"))) else {
        return false;
    };
    valid_repo(&format!("tag/{tag}"))
        && (missing == format!("{releases}/latest/download/{name}")
            || missing == format!("{releases}/download/{tag}/{name}"))
}

// WinINet's manual proxy can be shared or mapped per protocol. Only HTTPS
// destinations are allowed here. Never override an explicit process proxy.
#[cfg(windows)]
fn proxy_server(value: &str, explicit: bool) -> Option<&str> {
    if explicit {
        return None;
    }
    let value = if value.contains('=') {
        value
            .split(';')
            .filter_map(|part| part.split_once('='))
            .find(|(protocol, _)| protocol.trim().eq_ignore_ascii_case("https"))?
            .1
    } else {
        value
    };
    Some(value.trim()).filter(|v| !v.is_empty())
}

#[cfg(windows)]
fn bypass_list(value: &str) -> String {
    value
        .split(';')
        .map(str::trim)
        .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("<local>"))
        .map(|v| {
            v.strip_prefix("*.").map_or_else(
                || v.to_ascii_lowercase(),
                |suffix| format!(".{}", suffix.to_ascii_lowercase()),
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(windows)]
fn windows_proxy() -> Result<Option<reqwest::Proxy>> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let explicit = ["HTTPS_PROXY", "ALL_PROXY"]
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty()));
    let Ok(key) = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings")
    else {
        return Ok(None);
    };
    if key.get_value::<u32, _>("ProxyEnable").unwrap_or(0) == 0 {
        return Ok(None);
    }
    let server = key
        .get_value::<String, _>("ProxyServer")
        .unwrap_or_default();
    let Some(server) = proxy_server(&server, explicit) else {
        return Ok(None);
    };
    let exceptions = key
        .get_value::<String, _>("ProxyOverride")
        .unwrap_or_default();
    let bypass = reqwest::NoProxy::from_env()
        .or_else(|| reqwest::NoProxy::from_string(&bypass_list(&exceptions)));
    let proxy = reqwest::Proxy::https(server)
        .map_err(|_| CHECK)?
        .no_proxy(bypass);
    Ok(Some(proxy))
}

fn client(redirect: Policy) -> Result<reqwest::Client> {
    let builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .read_timeout(Duration::from_secs(30))
        .redirect(redirect);
    #[cfg(windows)]
    let builder = match windows_proxy()? {
        Some(proxy) => builder.proxy(proxy),
        None => builder,
    };
    #[cfg(target_os = "macos")]
    let builder = super::macos::with_system_proxy(builder)?;
    builder.build().map_err(|_| CHECK)
}

enum Failure {
    Transient,
    Permanent(&'static str),
}
type Attempt<T> = std::result::Result<T, Failure>;

impl From<&'static str> for Failure {
    fn from(message: &'static str) -> Self {
        Self::Permanent(message)
    }
}

fn retry_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 500 | 502 | 503 | 504)
}

async fn retry<T, F: std::future::Future<Output = Attempt<T>>>(
    message: &'static str,
    budget: Duration,
    mut operation: impl FnMut(usize) -> F,
) -> Result<T> {
    tokio::time::timeout(budget, async {
        for (index, delay) in [0, 500, 1500].into_iter().enumerate() {
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            match operation(index).await {
                Ok(value) => return Ok(value),
                Err(Failure::Transient) => continue,
                Err(Failure::Permanent(e)) => return Err(e),
            }
        }
        Err(message)
    })
    .await
    .unwrap_or(Err(message))
}

async fn send(
    request: reqwest::RequestBuilder,
    message: &'static str,
) -> Attempt<reqwest::Response> {
    let response = request.send().await.map_err(|e| {
        if e.is_timeout() || e.is_connect() || e.is_request() {
            Failure::Transient
        } else {
            Failure::Permanent(message)
        }
    })?;
    if retry_status(response.status())
        && !response
            .headers()
            .contains_key(reqwest::header::RETRY_AFTER)
    {
        return Err(Failure::Transient);
    }
    Ok(response)
}

pub(super) async fn manifest(repo: &str, name: &str) -> Result<Option<Vec<u8>>> {
    if !valid_repo(repo) || !matches!(name, super::APP_FEED | super::PLUGIN_FEED) {
        return Err(CHECK);
    }
    let latest = format!("https://github.com/{repo}/releases/latest");
    let url = format!("{latest}/download/{name}");
    retry(CHECK, Duration::from_secs(45), |_| async {
        let response = request(&url, false).await?;
        let missing = response.url().as_str();
        if response.status() == reqwest::StatusCode::NOT_FOUND
            && (missing == url || cfg!(target_os = "macos"))
        {
            let probe = send(
                client(Policy::none())?
                    .get(&latest)
                    .timeout(Duration::from_secs(12)),
                CHECK,
            )
            .await?;
            let target = probe
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok());
            // An existing Windows Latest need not have a Mac attachment yet.
            // Only suppress a missing Mac feed on a valid redirect for this repository.
            #[cfg(target_os = "macos")]
            if unpublished_mac_feed(repo, name, missing, probe.status(), target) {
                return Ok(None);
            }
            if missing == url && no_release(repo, probe.status(), target) {
                return Ok(None);
            }
            return Err(Failure::Permanent(if probe.status().is_redirection() {
                MISSING
            } else {
                CHECK
            }));
        }
        read(response, MAX_MANIFEST as u64, None, |_| Ok(()))
            .await
            .map(Some)
    })
    .await
}

pub(super) async fn fetch(
    url: &str,
    max: u64,
    expected: u64,
    progress: impl FnMut(u64) -> Result<()> + Clone,
) -> Result<Vec<u8>> {
    if expected > max {
        return Err(SIZE);
    }
    retry(ERROR, Duration::from_secs(1800), |attempt| {
        let mut progress = progress.clone();
        async move {
            // Restart with an empty buffer. Never append to an interrupted download.
            if attempt > 0 {
                progress(0)?;
            }
            read(request(url, true).await?, max, Some(expected), progress).await
        }
    })
    .await
}

async fn request(url: &str, asset: bool) -> Attempt<reqwest::Response> {
    let url = url::Url::parse(url).map_err(|_| ERROR)?;
    if !allowed(&url) {
        return Err(ERROR.into());
    }
    let client = client(Policy::custom(|a| {
        if a.previous().len() < 5 && allowed(a.url()) {
            a.follow()
        } else {
            a.stop()
        }
    }))?;
    let req = client
        .get(url)
        .timeout(Duration::from_secs(if asset { 1800 } else { 30 }));
    send(req, if asset { ERROR } else { CHECK }).await
}

async fn read(
    mut response: reqwest::Response,
    max: u64,
    expected: Option<u64>,
    mut progress: impl FnMut(u64) -> Result<()>,
) -> Attempt<Vec<u8>> {
    if response.status() != reqwest::StatusCode::OK {
        return Err(Failure::Permanent(if expected.is_some() {
            ERROR
        } else {
            CHECK
        }));
    }
    let limit = expected.unwrap_or(max);
    if limit > max || response.content_length().is_some_and(|len| len > limit) {
        return Err(SIZE.into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Transient)? {
        let n = bytes.len() as u64 + chunk.len() as u64;
        if n > limit {
            return Err(SIZE.into());
        }
        progress(n)?;
        bytes.try_reserve(chunk.len()).map_err(|_| SIZE)?;
        bytes.extend_from_slice(&chunk);
    }
    if expected.is_some_and(|n| bytes.len() as u64 != n) {
        return Err(SIZE.into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn explicit_proxy_receives_the_https_tunnel_without_contacting_github() {
        use std::{io::BufRead, net::TcpListener, process::Command};
        // A subprocess keeps the environment local to this test even under
        // parallel libtest. The destination and proxy are both loopback.
        const CHILD: &str = "UIPILOT_TEST_PROXY_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let _ = client(Policy::none())
                .unwrap()
                .get("https://127.0.0.1:1/")
                .timeout(Duration::from_secs(1))
                .send()
                .await;
            return;
        }
        for proxy_var in ["HTTPS_PROXY", "all_proxy"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            for key in [
                "HTTPS_PROXY",
                "https_proxy",
                "ALL_PROXY",
                "all_proxy",
                "NO_PROXY",
                "no_proxy",
            ] {
                cmd.env_remove(key);
            }
            let status = cmd
                .env(CHILD, "1")
                .env(
                    proxy_var,
                    format!("http://{}", listener.local_addr().unwrap()),
                )
                .arg("explicit_proxy_receives_the_https_tunnel_without_contacting_github")
                .output()
                .unwrap()
                .status;
            assert!(status.success());
            let (stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            std::io::BufReader::new(stream)
                .read_line(&mut request)
                .unwrap();
            assert!(request.starts_with("CONNECT 127.0.0.1:1 "));
        }
    }

    #[cfg(windows)]
    #[test]
    fn select_only_https_or_shared_proxy_without_overriding_environment() {
        assert_eq!(proxy_server("proxy:8080", false), Some("proxy:8080"));
        assert_eq!(
            proxy_server("http=a:1; HTTPS=b:2;ftp=c:3", false),
            Some("b:2")
        );
        assert_eq!(proxy_server("http=a:1", false), None);
        assert_eq!(proxy_server("proxy:8080", true), None);
        assert_eq!(proxy_server(" ", false), None);
        assert_eq!(
            bypass_list("localhost;*.example.org;<local>;"),
            "localhost,.example.org"
        );
    }

    #[tokio::test]
    async fn retries_recover_and_stop_at_the_limit() {
        let mut calls = 0;
        let result = retry(CHECK, Duration::from_secs(10), |i| {
            calls += 1;
            std::future::ready(if i == 0 {
                Err(Failure::Transient)
            } else {
                Ok(42)
            })
        })
        .await;
        assert_eq!(result, Ok(42));
        assert_eq!(calls, 2);
        calls = 0;
        let result = retry(ERROR, Duration::from_secs(10), |_| {
            calls += 1;
            std::future::ready(Err::<(), _>(Failure::Transient))
        })
        .await;
        assert_eq!(result, Err(ERROR));
        assert_eq!(calls, 3);
    }

    #[tokio::test]
    async fn never_retry_policy_size_or_cancellation_errors() {
        for message in [SIZE, MISSING, "已停止自动下载"] {
            let mut calls = 0;
            let result = retry(ERROR, Duration::from_secs(10), |_| {
                calls += 1;
                std::future::ready(Err::<(), _>(Failure::Permanent(message)))
            })
            .await;
            assert_eq!(result, Err(message));
            assert_eq!(calls, 1);
        }
        for code in [301, 403, 404, 407, 429] {
            assert!(!retry_status(reqwest::StatusCode::from_u16(code).unwrap()));
        }
        for code in [408, 500, 502, 503, 504] {
            assert!(retry_status(reqwest::StatusCode::from_u16(code).unwrap()));
        }
    }

    #[tokio::test]
    async fn interrupted_stream_is_discarded_before_retry() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for body in ["bad", "good"] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0; 1024];
                let _ = socket.read(&mut buf).await.unwrap();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n{body}"
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                socket.shutdown().await.unwrap();
            }
        });
        // Use a private loopback client for the fixture. Production accepts HTTPS only.
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let result = retry(ERROR, Duration::from_secs(5), |_| async {
            let response = send(client.get(&endpoint), ERROR).await?;
            read(response, 4, Some(4), |_| Ok(())).await
        })
        .await;
        assert_eq!(result.unwrap(), b"good");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_stalled_operation_cannot_exceed_the_overall_budget() {
        let result = retry(CHECK, Duration::from_millis(10), |_| {
            std::future::pending::<Attempt<()>>()
        })
        .await;
        assert_eq!(result, Err(CHECK));
    }

    #[test]
    fn only_confirmed_empty_release_list_suppresses_manifest_not_found() {
        use reqwest::StatusCode;
        let repo = "owner/app";
        let list = Some("https://github.com/owner/app/releases");
        assert!(super::no_release(repo, StatusCode::FOUND, list));
        assert!(!super::no_release(repo, StatusCode::NOT_FOUND, list));
        assert!(!super::no_release(repo, StatusCode::FOUND, None));
        for target in [
            "https://github.com/owner/app/releases/tag/v1",
            "https://github.com/owner/other/releases",
            "https://github.com.example.org/owner/app/releases",
        ] {
            assert!(!super::no_release(repo, StatusCode::FOUND, Some(target)));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn windows_only_latest_is_not_a_mac_network_error() {
        use reqwest::StatusCode;
        let repo = "test/releases";
        let target = Some("https://github.com/test/releases/releases/tag/v0.23.4");
        let missing = |path: &str, status| {
            unpublished_mac_feed(repo, "plugins-macos.json", path, status, target)
        };
        for path in [
            "https://github.com/test/releases/releases/latest/download/plugins-macos.json",
            "https://github.com/test/releases/releases/download/v0.23.4/plugins-macos.json",
        ] {
            assert!(missing(path, StatusCode::FOUND));
            assert!(!missing(path, StatusCode::NOT_FOUND));
        }
        for path in [
            "https://github.com/wrong/repo/releases/download/v0.23.4/plugins-macos.json",
            "https://github.com/test/releases/releases/download/v0.23.3/plugins-macos.json",
            "https://github.com/test/releases/releases/download/v0.23.4/plugins.json",
            "https://release-assets.githubusercontent.com/path/plugins-macos.json",
        ] {
            assert!(!missing(path, StatusCode::FOUND));
        }
    }

    #[test]
    fn restrict_redirects() {
        for url in [
            "http://github.com",
            "https://github.com.example.com",
            "https://github.com:444/a",
            "https://user@github.com",
            "https://127.0.0.1",
        ] {
            assert!(!super::allowed(&url.parse().unwrap()));
        }
        assert!(super::allowed(
            &"https://release-assets.githubusercontent.com/path?q=s"
                .parse()
                .unwrap()
        ));
    }
}
