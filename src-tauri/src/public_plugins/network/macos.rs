//! The installed request owns the allowlist. Cancellation retires its broker calls
//! before runtime-data permits are drained; no management lock spans DNS or HTTPS.
use super::{
    broker::{
        PluginHttpsBroker, PluginNetworkErrorCode as Error, PluginNetworkRequest,
        PluginNetworkResponse,
    },
    registry::PluginNetworkContextIdentity,
};
use crate::public_plugins::request_contract::PluginRequestContext;
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Instant,
};

use crate::public_plugins::{
    manifest::PluginNetworkCredential,
    sensitive_bytes::{valid_bearer, SensitiveBytes},
};
pub(crate) type ReadBearer = Arc<
    dyn Fn(&str, &str) -> Result<Option<crate::macos_keychain::SecretBytes>, Error> + Send + Sync,
>;
pub(crate) struct NetworkBinding {
    credentials: Vec<PluginNetworkCredential>,
    read_bearer: Option<ReadBearer>,
    credential_health: std::sync::OnceLock<Result<(), Error>>,
    broker: Arc<PluginHttpsBroker>,
    context: PluginNetworkContextIdentity,
    hosts: BTreeSet<String>,
    deadline: Instant,
    active: Mutex<bool>,
    cancelled: tokio_util::sync::CancellationToken,
}
impl NetworkBinding {
    pub(crate) fn native_broker() -> Result<Arc<PluginHttpsBroker>, Error> {
        PluginHttpsBroker::new().map(Arc::new)
    }
    pub(crate) fn bind(
        broker: Arc<PluginHttpsBroker>,
        context: &PluginRequestContext,
        epoch: u64,
        hosts: &[String],
        deadline: Instant,
        credentials: &[PluginNetworkCredential],
        read_bearer: Option<ReadBearer>,
    ) -> Result<Arc<Self>, Error> {
        let identity = PluginNetworkContextIdentity::new(
            &context.plugin_id,
            context.plugin_generation,
            epoch,
            epoch,
            &context.request_id,
        )
        .map_err(|_| Error::ExpiredRequest)?;
        if hosts.is_empty()
            || hosts.len() > 8
            || hosts.iter().any(|h| !crate::manifest::valid_https_host(h))
        {
            return Err(Error::PermissionDenied);
        }
        Ok(Arc::new(Self {
            broker,
            context: identity,
            credentials: credentials.to_vec(),
            read_bearer,
            credential_health: Default::default(),
            hosts: hosts.iter().cloned().collect(),
            deadline,
            active: Mutex::new(true),
            cancelled: Default::default(),
        }))
    }
    fn current(&self) -> bool {
        Instant::now() < self.deadline && self.active.lock().is_ok_and(|active| *active)
    }
    pub(crate) fn retire(&self) {
        if let Ok(mut active) = self.active.lock() {
            *active = false;
            self.cancelled.cancel();
            self.broker.cancel_context(&self.context);
        }
    }
    pub(crate) fn require_host(&self, hostname: &str) -> Result<(), Error> {
        if !self.current() {
            return Err(Error::ExpiredRequest);
        }
        if !self.hosts.contains(hostname) {
            return Err(Error::NetworkTargetDenied);
        }
        Ok(())
    }
    pub(crate) async fn request(
        self: &Arc<Self>,
        request: PluginNetworkRequest,
    ) -> Result<PluginNetworkResponse, Error> {
        self.execute(request, false).await
    }
    pub(crate) async fn execute(
        self: &Arc<Self>,
        request: PluginNetworkRequest,
        deny_redirects: bool,
    ) -> Result<PluginNetworkResponse, Error> {
        let mut prepared = self.prepare(request).await?;
        if deny_redirects {
            prepared.deny_redirects();
        }
        self.deliver(prepared).await
    }

    pub(crate) async fn prepare(
        self: &Arc<Self>,
        request: PluginNetworkRequest,
    ) -> Result<super::broker::PreparedPluginNetworkCall, Error> {
        if !self.credentials.is_empty() {
            // SecItem can outlive its caller. Reserve a bounded slot for the
            // native call itself, while allowing the request lease to drain.
            static READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
            let permit = READS
                .try_acquire()
                .map_err(|_| Error::NetworkLimitExceeded)?;
            let owner = self.clone();
            let work = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                owner.admit(request)
            });
            tokio::select! {
                biased;
                _ = self.cancelled.cancelled() => return Err(Error::ExpiredRequest),
                _ = tokio::time::sleep_until(self.deadline.into()) => return Err(Error::ExpiredRequest),
                result = work => result.map_err(|_| Error::CredentialUnavailable)?,
            }
        } else {
            self.admit(request)
        }
    }

    fn admit(
        &self,
        request: PluginNetworkRequest,
    ) -> Result<super::broker::PreparedPluginNetworkCall, Error> {
        if !self.current() {
            return Err(Error::ExpiredRequest);
        }
        // Read durable records afresh for each admitted invocation. Cache only
        // the health verdict. A later command gets a new cell after recovery.
        self.credential_health
            .get_or_init(|| {
                let keys: BTreeSet<_> = self
                    .credentials
                    .iter()
                    .map(|c| c.setting_key.as_str())
                    .collect();
                for key in keys {
                    if !self.current() {
                        return Err(Error::ExpiredRequest);
                    }
                    let reader = self.read_bearer.as_ref().ok_or(Error::PermissionDenied)?;
                    let record = reader(&self.context.plugin_id, key)
                        .map_err(|_| Error::PermissionDenied)?;
                    if record.is_some_and(|secret| !valid_bearer(secret.as_bytes())) {
                        return Err(Error::PermissionDenied);
                    }
                }
                Ok(())
            })
            .as_ref()
            .map_err(|err| *err)?;
        if !self.current() {
            return Err(Error::ExpiredRequest);
        }
        let prepared = self.broker.admit_with_credentials(
            &self.context,
            &self.hosts,
            &self.credentials,
            request,
            |binding| {
                if !self.current() {
                    return Err(Error::ExpiredRequest);
                }
                let reader = self
                    .read_bearer
                    .as_ref()
                    .ok_or(Error::CredentialUnavailable)?;
                let secret = reader(&self.context.plugin_id, &binding.setting_key)?
                    .ok_or(Error::CredentialUnavailable)?;
                if !self.current() {
                    return Err(Error::ExpiredRequest);
                }
                if !valid_bearer(secret.as_bytes()) {
                    return Err(Error::CredentialUnavailable);
                }
                Ok(SensitiveBytes::new(secret.as_bytes().to_vec()))
            },
            || {},
        )?;
        if !self.current() {
            return Err(Error::ExpiredRequest);
        }
        Ok(prepared)
    }

    /// Fixed business service only. The public network method never accepts image bytes.
    pub(crate) async fn recognize_image(
        self: &Arc<Self>,
        image: &crate::macos_launcher_image_session::OcrImage,
        id: &str,
        authenticate: impl FnOnce() -> Result<PluginNetworkRequest, &'static str>,
    ) -> Result<crate::public_plugins::baidu_ocr::BaiduResponse, &'static str> {
        use crate::public_plugins::{baidu_ocr as ocr, host_services::network_code};
        self.require_host("aip.baidubce.com")
            .map_err(network_code)?;
        image.claim(
            &self.context.plugin_id,
            self.context.plugin_generation,
            &self.context.request_id,
            id,
        )?;
        let auth = authenticate()?;
        if auth.url != ocr::TOKEN_URL
            || auth.method != super::broker::PluginNetworkRequestMethod::Post
        {
            return Err("invalidServiceRequest");
        }
        let response = self.execute(auth, true).await.map_err(network_code)?;
        let original = image.original()?;
        let token = ocr::access_token(response.status, &response.body)?;
        let mut upload = self
            .prepare(ocr::form_request(ocr::OCR_URL, Default::default()))
            .await
            .map_err(network_code)?;
        upload
            .baidu_ocr_upload(&token, &original)
            .map_err(network_code)?;
        let reply = self.deliver(upload).await.map_err(network_code)?;
        if !image.current() {
            return Err("expiredRequest");
        }
        ocr::parse_response(reply.status, &reply.body)
    }

    async fn deliver(
        self: &Arc<Self>,
        prepared: super::broker::PreparedPluginNetworkCall,
    ) -> Result<PluginNetworkResponse, Error> {
        let owner = self.clone();
        let redirect = Arc::new(
            move |identity: &super::registry::PluginNetworkCallIdentity, hostname: &str| {
                identity.context == owner.context
                    && owner.hosts.contains(hostname)
                    && owner.current()
            },
        );
        let response = tokio::time::timeout_at(
            self.deadline.into(),
            self.broker.execute(prepared, redirect),
        )
        .await
        .map_err(|_| Error::ExpiredRequest)??;
        let active = self.active.lock().map_err(|_| Error::ExpiredRequest)?;
        if !*active
            || Instant::now() >= self.deadline
            || response.identity().context != self.context
        {
            return Err(Error::ExpiredRequest);
        }
        response.deliver()
    }
}

#[cfg(test)]
pub(crate) fn offline_broker(
    responses: Vec<(u16, Vec<u8>)>,
) -> (
    Arc<PluginHttpsBroker>,
    impl Fn() -> Vec<(String, String, Vec<u8>)>,
) {
    use super::{
        registry::PluginNetworkRequestRegistry,
        transport::{BoundedDnsResolver, DeterministicHttpsTransport, NativeHttpsResponse},
    };
    let resolver = BoundedDnsResolver::with_lookup(1, 2, |_, port| {
        Ok(vec![std::net::SocketAddr::from(([8, 8, 8, 8], port))])
    });
    let transport = Arc::new(DeterministicHttpsTransport::new(
        responses
            .into_iter()
            .map(|(status, body)| {
                Ok(NativeHttpsResponse {
                    status,
                    headers: vec![],
                    body,
                })
            })
            .collect(),
    ));
    let broker = PluginHttpsBroker::with_dependencies(
        PluginNetworkRequestRegistry::default(),
        resolver,
        transport.clone(),
    );
    (Arc::new(broker), move || {
        transport
            .take_requests()
            .into_iter()
            .map(|r| (r.hostname, r.path_and_query, r.body))
            .collect()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::{
        registry::PluginNetworkRequestRegistry,
        transport::{
            BoundedDnsResolver, HttpsTransport, HttpsTransportFuture, NativeHttpsRequest,
            NativeHttpsResponse,
        },
    };
    use super::*;
    use tokio::sync::Notify;
    #[derive(Default)]
    pub(crate) struct Slow {
        pub(crate) started: Notify,
        pub(crate) resume: Notify,
    }
    impl HttpsTransport for Slow {
        fn execute<'a>(
            &'a self,
            _: NativeHttpsRequest,
            _: &'a tokio_util::sync::CancellationToken,
        ) -> HttpsTransportFuture<'a> {
            Box::pin(async move {
                self.started.notify_one();
                self.resume.notified().await;
                Ok(NativeHttpsResponse {
                    status: 200,
                    headers: vec![],
                    body: b"late".to_vec(),
                })
            })
        }
    }
    pub(crate) fn late_broker() -> (Arc<PluginHttpsBroker>, Arc<Slow>) {
        let slow = Arc::new(Slow::default());
        let broker = Arc::new(PluginHttpsBroker::with_dependencies(
            PluginNetworkRequestRegistry::default(),
            BoundedDnsResolver::with_lookup(1, 2, |_, port| {
                Ok(vec![std::net::SocketAddr::from(([8, 8, 8, 8], port))])
            }),
            slow.clone(),
        ));
        (broker, slow)
    }
    #[tokio::test]
    async fn retiring_during_network_io_rejects_late_response_and_disallows_future_admission() {
        let (broker, slow) = late_broker();
        let binding = NetworkBinding::bind(
            broker,
            &PluginRequestContext {
                plugin_id: "com.uipilot.demo-http".into(),
                plugin_generation: 1,
                request_id: "public-request-0000000000000001".into(),
            },
            1,
            &["httpbin.org".into()],
            Instant::now() + std::time::Duration::from_secs(10),
            &[],
            None,
        )
        .unwrap();
        let request = || {
            serde_json::from_value::<PluginNetworkRequest>(
                serde_json::json!({"url":"https://httpbin.org/get","method":"GET"}),
            )
            .unwrap()
        };
        let running = binding.clone();
        let job = tokio::spawn(async move { running.request(request()).await });
        slow.started.notified().await;
        binding.retire();
        assert_eq!(
            binding.request(request()).await.unwrap_err(),
            Error::ExpiredRequest
        );
        slow.resume.notify_one();
        assert_eq!(job.await.unwrap().unwrap_err(), Error::ExpiredRequest);
    }
}

#[cfg(test)]
mod credential_tests {
    use super::super::{
        registry::PluginNetworkRequestRegistry,
        transport::{BoundedDnsResolver, DeterministicHttpsTransport, NativeHttpsResponse},
    };
    use super::*;
    use serde_json::json;
    use std::{sync::mpsc, time::Duration};

    fn request(host: &str) -> PluginNetworkRequest {
        serde_json::from_value(
            json!({"url":format!("https://{host}/test"),"method":"GET","credential":"ref"}),
        )
        .unwrap()
    }
    fn binding(reader: ReadBearer) -> (Arc<NetworkBinding>, Arc<DeterministicHttpsTransport>) {
        let transport = Arc::new(DeterministicHttpsTransport::new(vec![Ok(
            NativeHttpsResponse {
                status: 200,
                headers: vec![],
                body: vec![],
            },
        )]));
        let broker = PluginHttpsBroker::with_dependencies(
            PluginNetworkRequestRegistry::default(),
            BoundedDnsResolver::with_lookup(1, 2, |_, port| {
                Ok(vec![std::net::SocketAddr::from(([8, 8, 8, 8], port))])
            }),
            transport.clone(),
        );
        let context = PluginRequestContext {
            plugin_id: "com.test.owner".into(),
            plugin_generation: 1,
            request_id: "public-request-0000000000000001".into(),
        };
        let declaration = serde_json::from_value(
            json!({"id":"ref","settingKey":"token","type":"bearer","host":"api.example.com"}),
        )
        .unwrap();
        let binding = NetworkBinding::bind(
            Arc::new(broker),
            &context,
            1,
            &["api.example.com".into(), "other.example.com".into()],
            Instant::now() + Duration::from_secs(5),
            &[declaration],
            Some(reader),
        )
        .unwrap();
        (binding, transport)
    }

    #[tokio::test]
    async fn bearer_targets_only_its_declared_host_and_is_sensitive_on_the_wire() {
        let (net, transport) = binding(Arc::new(|id, key| {
            assert_eq!((id, key), ("com.test.owner", "token"));
            Ok(Some(crate::macos_keychain::SecretBytes::new(
                b"synthetic==".to_vec(),
            )))
        }));
        assert_eq!(
            net.request(request("other.example.com")).await.err(),
            Some(Error::NetworkTargetDenied)
        );
        assert_eq!(
            net.request(request("api.example.com"))
                .await
                .unwrap()
                .status,
            200
        );
        let sent = transport.take_requests();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].sensitive_headers.len(), 1);
        let (name, value) = &sent[0].sensitive_headers[0];
        assert_eq!(name.as_str(), "authorization");
        assert!(value.is_sensitive());
        assert_eq!(value.as_bytes(), b"Bearer synthetic==");
    }

    #[tokio::test]
    async fn credential_record_health_controls_ordinary_and_referenced_requests_until_replacement()
    {
        let durable = Arc::new(Mutex::new(Some(b"invalid token".to_vec())));
        let slot = durable.clone();
        let reader: ReadBearer = Arc::new(move |_, _| {
            Ok(slot
                .lock()
                .unwrap()
                .clone()
                .map(crate::macos_keychain::SecretBytes::new))
        });
        let ordinary = || {
            let mut input = request("api.example.com");
            input.credential = None;
            input
        };
        let (old, transport) = binding(reader.clone());
        assert_eq!(
            old.request(ordinary()).await.err(),
            Some(Error::PermissionDenied)
        );
        assert_eq!(
            old.request(request("api.example.com")).await.err(),
            Some(Error::PermissionDenied)
        );
        *durable.lock().unwrap() = None;
        assert_eq!(
            old.request(ordinary()).await.err(),
            Some(Error::PermissionDenied)
        );
        assert!(transport.take_requests().is_empty());
        old.retire();
        let (missing, transport) = binding(reader.clone());
        assert_eq!(
            missing.request(request("api.example.com")).await.err(),
            Some(Error::CredentialUnavailable)
        );
        assert_eq!(missing.request(ordinary()).await.unwrap().status, 200);
        assert!(transport.take_requests()[0].sensitive_headers.is_empty());
        missing.retire();
        *durable.lock().unwrap() = Some(b"restored==".to_vec());
        let (fresh, transport) = binding(reader);
        assert_eq!(
            fresh
                .request(request("api.example.com"))
                .await
                .unwrap()
                .status,
            200
        );
        assert_eq!(
            transport.take_requests()[0].sensitive_headers[0]
                .1
                .as_bytes(),
            b"Bearer restored=="
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn retiring_during_keychain_read_sends_no_request_and_releases_no_response() {
        let (entered, waiting) = mpsc::channel();
        let (resume, blocked) = mpsc::channel();
        let blocked = Mutex::new(blocked);
        let (net, transport) = binding(Arc::new(move |_, _| {
            entered.send(()).unwrap();
            blocked
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(3))
                .unwrap();
            Ok(Some(crate::macos_keychain::SecretBytes::new(
                b"synthetic".to_vec(),
            )))
        }));
        let run = net.clone();
        let caller = tokio::spawn(async move { run.request(request("api.example.com")).await });
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        net.retire();
        assert_eq!(caller.await.unwrap().err(), Some(Error::ExpiredRequest));
        resume.send(()).unwrap();
        assert!(transport.take_requests().is_empty());
    }
}
