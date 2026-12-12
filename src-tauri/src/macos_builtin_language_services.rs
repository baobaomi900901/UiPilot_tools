//! Fixed-provider operations owned by the main launcher.
use crate::{
    credentials::macos::{Retire, Store},
    host_capabilities::require_main,
    macos_host::visible_invocation,
    macos_keychain::NativeKeychain,
    macos_launcher_image::{decode_rgba, encode_png, ImportError, INPUT, ORIGINAL},
    public_plugins::{
        baidu_ocr,
        host_services::{self, YoudaoInput},
        network::{
            broker::{PluginNetworkRequestBody, PluginNetworkRequestMethod},
            PluginNetworkRequest,
        },
    },
    settings::{BuiltinFeature, SettingsStore},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::{Client, Request, RequestBuilder};
use serde::Serialize;
use std::{
    future::Future,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tauri::{Manager, WebviewWindow};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

type Result<T> = std::result::Result<T, &'static str>;
const YOUDAO_URL: &str = "https://openapi.youdao.com/api";
const MAX_RESPONSE: usize = 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(60);

static OCR: Mutex<Option<CancellationToken>> = Mutex::new(None);
static TRANSLATE: Mutex<Option<CancellationToken>> = Mutex::new(None);

fn slot(feature: BuiltinFeature) -> Option<&'static Mutex<Option<CancellationToken>>> {
    match feature {
        BuiltinFeature::Ocr => Some(&OCR),
        BuiltinFeature::Translate => Some(&TRANSLATE),
        _ => None,
    }
}

pub(crate) fn retire(feature: BuiltinFeature) {
    if let Some(mut current) = slot(feature).and_then(|slot| slot.lock().ok()) {
        if let Some(token) = current.take() {
            token.cancel();
        }
    }
}

fn check_current(app: &tauri::AppHandle, invocation: u64, feature: BuiltinFeature) -> Result<()> {
    if visible_invocation(app) != Some(invocation) {
        return Err("expiredRequest");
    }
    app.state::<SettingsStore>()
        .with_enabled_builtin(feature, || ())
        .map_err(|_| "featureDisabled")
}

struct Call {
    app: tauri::AppHandle,
    invocation: u64,
    feature: BuiltinFeature,
    token: CancellationToken,
    on_credential_change: Retire,
}

impl Call {
    fn begin(window: &WebviewWindow, invocation_id: &str, feature: BuiltinFeature) -> Result<Self> {
        require_main(window)?;
        let invocation = invocation_id.parse().map_err(|_| "expiredRequest")?;
        let app = window.app_handle();
        let token = CancellationToken::new();
        app.state::<SettingsStore>()
            .with_enabled_builtin(feature, || {
                if visible_invocation(app) != Some(invocation) {
                    return Err("expiredRequest");
                }
                let mut current = slot(feature)
                    .ok_or("invalidServiceRequest")?
                    .lock()
                    .map_err(|_| "expiredRequest")?;
                if let Some(previous) = current.replace(token.clone()) {
                    previous.cancel();
                }
                Ok(())
            })
            .map_err(|_| "featureDisabled")??;
        let retire_token = token.clone();
        Ok(Self {
            app: app.clone(),
            invocation,
            feature,
            token,
            on_credential_change: Arc::new(move || retire_token.cancel()),
        })
    }

    fn current(&self) -> Result<()> {
        if self.token.is_cancelled() {
            return Err("expiredRequest");
        }
        check_current(&self.app, self.invocation, self.feature)
    }

    async fn run<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        // A hidden/replaced presentation can also retire an in-flight upload.
        let watch_visibility = async {
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                self.current()?;
            }
        };
        tokio::select! {
            biased;
            _ = self.token.cancelled() => Err("expiredRequest"),
            stale = watch_visibility => stale,
            result = tokio::time::timeout(DEADLINE, work) => {
                self.current()?;
                result.map_err(|_| "networkTimeout")?
            }
        }
    }

    fn credentials(&self) -> Arc<Store<NativeKeychain>> {
        self.app
            .state::<Arc<Store<NativeKeychain>>>()
            .inner()
            .clone()
    }
}

// Cancelled blocking workers retain their permit until the native read/decode actually finishes.
async fn prepare<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    static SLOTS: Semaphore = Semaphore::const_new(2);
    let permit = SLOTS.try_acquire().map_err(|_| "networkLimitExceeded")?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(|_| "credentialUnavailable")?
}

fn client() -> Result<&'static Client> {
    static CLIENT: OnceLock<Result<Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .timeout(DEADLINE)
                .build()
                .map_err(|_| "networkFailure")
        })
        .as_ref()
        .map_err(|err| *err)
}

fn signed_request(
    client: &Client,
    endpoint: &'static str,
    signed: PluginNetworkRequest,
) -> Result<Request> {
    if signed.url != endpoint
        || signed.method != PluginNetworkRequestMethod::Post
        || signed.headers.is_some()
        || signed.credential.is_some()
    {
        return Err("invalidServiceRequest");
    }
    let Some(PluginNetworkRequestBody::Form { value }) = signed.body else {
        return Err("invalidServiceRequest");
    };
    build(client.post(endpoint).form(&value))
}

fn build(builder: RequestBuilder) -> Result<Request> {
    builder.build().map_err(|_| "invalidServiceRequest")
}

fn network_error(error: reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "networkTimeout"
    } else {
        "networkFailure"
    }
}

async fn send(request: Request) -> Result<(u16, String)> {
    let mut reply = client()?.execute(request).await.map_err(network_error)?;
    let status = reply.status().as_u16();
    if reply
        .content_length()
        .is_some_and(|len| len > MAX_RESPONSE as u64)
    {
        return Err("networkResponseTooLarge");
    }
    let mut body = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(network_error)? {
        if chunk.len() > MAX_RESPONSE - body.len() {
            return Err("networkResponseTooLarge");
        }
        body.extend_from_slice(&chunk);
    }
    Ok((
        status,
        String::from_utf8(body).map_err(|_| "networkResponseInvalid")?,
    ))
}

fn normalized_image(image: &str) -> Result<String> {
    if image.len() > INPUT.div_ceil(3) * 4 {
        return Err("imageTooLarge");
    }
    let bytes = STANDARD.decode(image).map_err(|_| "invalidImage")?;
    if bytes.len() > INPUT {
        return Err("imageTooLarge");
    }
    let format = image::guess_format(&bytes).map_err(|_| "invalidImage")?;
    if !matches!(
        format,
        image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Bmp
    ) {
        return Err("invalidImage");
    }
    decode_rgba(&bytes, format)
        .and_then(|pixels| encode_png(&pixels, ORIGINAL))
        .map(|png| STANDARD.encode(png))
        .map_err(|err| match err {
            ImportError::TooLarge => "imageTooLarge",
            _ => "invalidImage",
        })
}

async fn recognize(
    auth: PluginNetworkRequest,
    image: &str,
    current: impl Fn() -> Result<()>,
    post: impl AsyncFn(Request) -> Result<(u16, String)>,
) -> Result<baidu_ocr::BaiduResponse> {
    current()?;
    let (status, body) = post(signed_request(client()?, baidu_ocr::TOKEN_URL, auth)?).await?;
    let token = baidu_ocr::access_token(status, &body)?;
    current()?;
    let request = build(
        client()?
            .post(baidu_ocr::OCR_URL)
            .query(&[("access_token", token.as_str())])
            .form(&[("image", image)]),
    )?;
    if request
        .body()
        .and_then(|body| body.as_bytes())
        .is_none_or(|bytes| bytes.len() > 8 * 1024 * 1024)
    {
        return Err("imageTooLarge");
    }
    let (status, body) = post(request).await?;
    current()?;
    baidu_ocr::parse_response(status, &body)
}

#[tauri::command]
pub(crate) async fn mac_builtin_ocr(
    window: WebviewWindow,
    invocation_id: String,
    image: String,
) -> Result<baidu_ocr::BaiduResponse> {
    let call = Call::begin(&window, &invocation_id, BuiltinFeature::Ocr)?;
    let credentials = call.credentials();
    let on_change = call.on_credential_change.clone();
    call.run(async {
        let (image, auth) = prepare(move || {
            let image = normalized_image(&image)?;
            Ok((image, credentials.prepare_baidu_ocr(&on_change)?))
        })
        .await?;
        recognize(auth, &image, || call.current(), send).await
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Translation {
    text: String,
    source_language: Option<String>,
}

async fn translate(
    input: YoudaoInput,
    signed: PluginNetworkRequest,
    post: impl AsyncFn(Request) -> Result<(u16, String)>,
) -> Result<Translation> {
    let result = if let Some(unchanged) = input.unchanged_response() {
        unchanged
    } else {
        let (status, body) = post(signed_request(client()?, YOUDAO_URL, signed)?).await?;
        host_services::parse_response(status, &body, &input)?
    };
    Ok(Translation {
        text: result.translations.join("\n"),
        source_language: result.source_language,
    })
}

#[tauri::command]
pub(crate) async fn mac_builtin_translate(
    window: WebviewWindow,
    invocation_id: String,
    text: String,
    from: String,
    to: String,
) -> Result<Translation> {
    let call = Call::begin(&window, &invocation_id, BuiltinFeature::Translate)?;
    let input = YoudaoInput::new(text, from, to);
    input.validate()?;
    let credentials = call.credentials();
    let on_change = call.on_credential_change.clone();
    call.run(async {
        let (input, signed) = prepare(move || {
            let signed = credentials.prepare_youdao(&input, &on_change)?;
            Ok((input, signed))
        })
        .await?;
        call.current()?;
        translate(input, signed, send).await
    })
    .await
}

fn validate_copy(feature: BuiltinFeature, text: &str) -> Result<()> {
    if !matches!(feature, BuiltinFeature::Ocr | BuiltinFeature::Translate)
        || text.is_empty()
        || text.len() > 1024 * 1024
        || text.contains('\0')
    {
        return Err("invalidServiceRequest");
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn mac_builtin_language_copy(
    window: WebviewWindow,
    invocation_id: String,
    feature: BuiltinFeature,
    text: String,
) -> Result<()> {
    use crate::clipboard_history::{copy_host_text, HostCopyError};
    require_main(&window)?;
    validate_copy(feature, &text)?;
    let invocation = invocation_id.parse().map_err(|_| "expiredRequest")?;
    let app = window.app_handle().clone();
    check_current(&app, invocation, feature)?;
    tauri::async_runtime::spawn_blocking(move || {
        let current = || check_current(&app, invocation, feature);
        current()?;
        copy_host_text(&text, || current().is_ok())
            .map(|_| ())
            .map_err(|error| match error {
                HostCopyError::OwnershipLost | HostCopyError::WriteUnconfirmed => {
                    "clipboardWriteUnconfirmed"
                }
                _ => current().err().unwrap_or("clipboardWriteFailed"),
            })
    })
    .await
    .map_err(|_| "clipboardWriteFailed")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, collections::BTreeMap, io::Cursor};

    fn png() -> String {
        let mut output = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut output, image::ImageFormat::Png)
            .unwrap();
        STANDARD.encode(output.into_inner())
    }

    fn auth() -> PluginNetworkRequest {
        baidu_ocr::authentication(&BTreeMap::from([
            ("apiKey".into(), "fixture-id".into()),
            ("secretKey".into(), "fixture-secret".into()),
        ]))
        .unwrap()
    }

    const TOKEN: &str = r#"{"access_token":"fixture-token","scope":"brain_ocr","expires_in":600}"#;

    #[test]
    fn only_copies_bounded_text_for_the_two_language_panels() {
        assert_eq!(validate_copy(BuiltinFeature::Ocr, "edited text"), Ok(()));
        assert_eq!(
            validate_copy(BuiltinFeature::Translate, ""),
            Err("invalidServiceRequest")
        );
        assert_eq!(
            validate_copy(BuiltinFeature::Translate, "a\0b"),
            Err("invalidServiceRequest")
        );
        assert_eq!(
            validate_copy(BuiltinFeature::Ocr, &"a".repeat(1024 * 1024 + 1)),
            Err("invalidServiceRequest")
        );
        assert_eq!(
            validate_copy(BuiltinFeature::Find, "text"),
            Err("invalidServiceRequest")
        );
    }

    #[test]
    fn rejects_large_or_invalid_images_before_credential_access() {
        assert!(normalized_image(&png()).is_ok());
        for image in [
            "data:image/png;base64,A",
            "not base64",
            "",
            &STANDARD.encode(b"not an image"),
        ] {
            assert_eq!(normalized_image(image), Err("invalidImage"));
        }
        let mut truncated = STANDARD.decode(png()).unwrap();
        truncated.truncate(35);
        assert_eq!(
            normalized_image(&STANDARD.encode(truncated)),
            Err("invalidImage")
        );
        assert_eq!(
            normalized_image(&"A".repeat(INPUT.div_ceil(3) * 4 + 1)),
            Err("imageTooLarge")
        );
    }

    #[tokio::test]
    async fn recognizes_and_translates_without_a_plugin_runtime() {
        let image = png();
        let count = Cell::new(0);
        let ocr = recognize(
            auth(),
            &image,
            || Ok(()),
            async |request| {
                count.set(count.get() + 1);
                assert_eq!(request.method(), reqwest::Method::POST);
                if count.get() == 1 {
                    assert_eq!(request.url().as_str(), baidu_ocr::TOKEN_URL);
                    return Ok((200, TOKEN.into()));
                }
                assert_eq!(request.url().host_str(), Some("aip.baidubce.com"));
                assert_eq!(request.url().path(), "/rest/2.0/ocr/v1/general_basic");
                assert_eq!(request.url().query(), Some("access_token=fixture-token"));
                let body = request.body().unwrap().as_bytes().unwrap();
                assert_eq!(
                    url::form_urlencoded::parse(body).collect::<Vec<_>>(),
                    vec![("image".into(), image.as_str().into())]
                );
                Ok((
                    200,
                    r#"{"words_result":[{"words":"你好"},{"words":"世界"}]}"#.into(),
                ))
            },
        )
        .await
        .unwrap();
        assert_eq!(count.get(), 2);
        assert_eq!(ocr.text, "你好\n世界");
        let input = YoudaoInput::new(ocr.text, "auto".into(), "en".into());
        let signed = input
            .request(
                &BTreeMap::from([
                    ("appId".into(), "fixture-id".into()),
                    ("appKey".into(), "fixture-secret".into()),
                ]),
                "nonce",
                "timestamp",
            )
            .unwrap();
        let translation = translate(input, signed, async |request| {
            assert_eq!(request.url().as_str(), YOUDAO_URL);
            let fields: BTreeMap<_, _> =
                url::form_urlencoded::parse(request.body().unwrap().as_bytes().unwrap()).collect();
            assert_eq!(fields["q"], "你好\n世界");
            assert_eq!(fields["signType"], "v3");
            assert!(!fields.values().any(|value| value == "fixture-secret"));
            Ok((
                200,
                r#"{"errorCode":"0","translation":["hello","world"],"l":"zh-CHS2en"}"#.into(),
            ))
        })
        .await
        .unwrap();
        assert_eq!(
            serde_json::to_value(translation).unwrap(),
            serde_json::json!({
                "text":"hello\nworld","sourceLanguage":"zh-CHS"
            })
        );
    }

    #[test]
    fn larger_bitmap_yields_a_full_resolution_lossless_png() {
        use image::GenericImageView;
        let mut bitmap = Cursor::new(Vec::new());
        let original = image::DynamicImage::new_rgb8(1280, 960);
        original
            .write_to(&mut bitmap, image::ImageFormat::Bmp)
            .unwrap();
        assert!(bitmap.get_ref().len() > ORIGINAL);
        let uploaded = STANDARD
            .decode(normalized_image(&STANDARD.encode(bitmap.get_ref())).unwrap())
            .unwrap();
        assert!(uploaded.len() <= ORIGINAL);
        assert_eq!(
            image::guess_format(&uploaded).unwrap(),
            image::ImageFormat::Png
        );
        let actual = image::load_from_memory(&uploaded).unwrap();
        assert_eq!(actual.dimensions(), original.dimensions());
        assert_eq!(actual.to_rgb8(), original.to_rgb8());
    }

    #[tokio::test]
    async fn disabling_the_saved_credential_during_auth_prevents_the_upload() {
        use std::os::unix::fs::DirBuilderExt;
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("uipilot-builtin-ocr-revoke-{}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let (prepare, disable) = crate::credentials::macos::synthetic_baidu(&dir);
        let cancelled = CancellationToken::new();
        let token = cancelled.clone();
        let retire: Retire = Arc::new(move || token.cancel());
        let result = recognize(
            prepare(&retire).unwrap(),
            &png(),
            || {
                if cancelled.is_cancelled() {
                    Err("expiredRequest")
                } else {
                    Ok(())
                }
            },
            async |request| {
                assert_eq!(request.url().as_str(), baidu_ocr::TOKEN_URL);
                disable();
                Ok((200, TOKEN.into()))
            },
        )
        .await;
        assert_eq!(result, Err("expiredRequest"));
        assert_eq!(prepare(&retire).unwrap_err(), "credentialDisabled");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn token_failure_returns_sanitized_error_and_never_uploads() {
        let result = recognize(
            auth(),
            &png(),
            || Ok(()),
            async |request| {
                assert_eq!(request.url().as_str(), baidu_ocr::TOKEN_URL);
                Ok((403, "fixture private detail".into()))
            },
        )
        .await;
        assert_eq!(result, Err("providerAuthentication"));
    }

    #[test]
    fn credentials_cannot_be_forwarded_to_another_endpoint() {
        let mut request = auth();
        request.url = "https://other.example/oauth".into();
        assert_eq!(
            signed_request(client().unwrap(), baidu_ocr::TOKEN_URL, request).err(),
            Some("invalidServiceRequest")
        );
    }
}
