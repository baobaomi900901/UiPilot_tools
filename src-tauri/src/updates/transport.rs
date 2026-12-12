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

pub(super) async fn manifest(repo: &str, name: &str) -> Result<Option<Vec<u8>>> {
    if !valid_repo(repo) || !matches!(name, "latest.json" | "plugins.json") {
        return Err(CHECK);
    }
    let latest = format!("https://github.com/{repo}/releases/latest");
    let url = format!("{latest}/download/{name}");
    let response = request(&url, false).await.map_err(|_| CHECK)?;
    if response.status() == reqwest::StatusCode::NOT_FOUND && response.url().as_str() == url {
        let probe = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .redirect(Policy::none())
            .build()
            .map_err(|_| CHECK)?
            .get(latest)
            .send()
            .await
            .map_err(|_| CHECK)?;
        let target = probe
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok());
        if no_release(repo, probe.status(), target) {
            return Ok(None);
        }
        return Err(if probe.status().is_redirection() {
            MISSING
        } else {
            CHECK
        });
    }
    read(response, MAX_MANIFEST as u64, None, |_| Ok(()))
        .await
        .map(Some)
        .map_err(|e| if e == ERROR { CHECK } else { e })
}

pub(super) async fn fetch(
    url: &str,
    max: u64,
    expected: u64,
    progress: impl FnMut(u64) -> Result<()>,
) -> Result<Vec<u8>> {
    read(request(url, true).await?, max, Some(expected), progress).await
}

async fn request(url: &str, asset: bool) -> Result<reqwest::Response> {
    let url = url::Url::parse(url).map_err(|_| ERROR)?;
    if !allowed(&url) {
        return Err(ERROR);
    }
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(if asset { 1800 } else { 30 }))
        .redirect(Policy::custom(|a| {
            if a.previous().len() < 5 && allowed(a.url()) {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .build()
        .map_err(|_| ERROR)?;
    client.get(url).send().await.map_err(|_| ERROR)
}

async fn read(
    mut response: reqwest::Response,
    max: u64,
    expected: Option<u64>,
    mut progress: impl FnMut(u64) -> Result<()>,
) -> Result<Vec<u8>> {
    if response.status() != reqwest::StatusCode::OK {
        return Err(ERROR);
    }
    let limit = expected.unwrap_or(max);
    if limit > max || response.content_length().is_some_and(|len| len > limit) {
        return Err(SIZE);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ERROR)? {
        let n = bytes.len() as u64 + chunk.len() as u64;
        if n > limit {
            return Err(SIZE);
        }
        progress(n)?;
        bytes.try_reserve(chunk.len()).map_err(|_| SIZE)?;
        bytes.extend_from_slice(&chunk);
    }
    if expected.is_some_and(|n| bytes.len() as u64 != n) {
        return Err(SIZE);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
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
