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

pub(crate) struct NetworkBinding {
    broker: Arc<PluginHttpsBroker>,
    context: PluginNetworkContextIdentity,
    hosts: BTreeSet<String>,
    deadline: Instant,
    active: Mutex<bool>,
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
            hosts: hosts.iter().cloned().collect(),
            deadline,
            active: Mutex::new(true),
        }))
    }
    fn current(&self) -> bool {
        Instant::now() < self.deadline && self.active.lock().is_ok_and(|active| *active)
    }
    pub(crate) fn retire(&self) {
        if let Ok(mut active) = self.active.lock() {
            *active = false;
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
    pub(crate) fn admit_local_service(&self, request: PluginNetworkRequest) -> Result<(), Error> {
        let active = self.active.lock().map_err(|_| Error::ExpiredRequest)?;
        if !*active || Instant::now() >= self.deadline {
            return Err(Error::ExpiredRequest);
        }
        self.broker
            .admit(&self.context, &self.hosts, request)
            .map(drop)
    }
    pub(crate) async fn execute(
        self: &Arc<Self>,
        request: PluginNetworkRequest,
        deny_redirects: bool,
    ) -> Result<PluginNetworkResponse, Error> {
        let mut prepared = self.admit(request)?;
        if deny_redirects {
            prepared.deny_redirects();
        }
        self.deliver(prepared).await
    }

    fn admit(
        &self,
        request: PluginNetworkRequest,
    ) -> Result<super::broker::PreparedPluginNetworkCall, Error> {
        let active = self.active.lock().map_err(|_| Error::ExpiredRequest)?;
        if !*active || Instant::now() >= self.deadline {
            return Err(Error::ExpiredRequest);
        }
        self.broker.admit(&self.context, &self.hosts, request)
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
        image.claim(&self.context.plugin_id, self.context.plugin_generation, &self.context.request_id, id)?;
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
            .admit(ocr::form_request(ocr::OCR_URL, Default::default()))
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
