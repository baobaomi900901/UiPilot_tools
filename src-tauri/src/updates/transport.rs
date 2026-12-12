use super::catalog::Result;
use reqwest::redirect::Policy;
use std::time::Duration;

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

pub(super) async fn fetch(
    url: &str,
    max: u64,
    expected: Option<u64>,
    mut progress: impl FnMut(u64) -> Result<()>,
) -> Result<Vec<u8>> {
    let url = url::Url::parse(url).map_err(|_| ERROR)?;
    if !allowed(&url) {
        return Err(ERROR);
    }
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(if expected.is_some() {
            1800
        } else {
            30
        }))
        .redirect(Policy::custom(|a| {
            if a.previous().len() < 5 && allowed(a.url()) {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .build()
        .map_err(|_| ERROR)?;
    let mut response = client.get(url).send().await.map_err(|_| ERROR)?;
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
