//! GPUI's HTTP client hook, used only to fetch remote images in mail. Plain
//! GET over [`kiln_net::Client`] on a short-lived thread per request;
//! anything that is not http(s) is refused.

use futures::future::BoxFuture;
use gpui_kit::http_client::{http, AsyncBody, HttpClient, Request, Response, Url};

/// Images larger than this are not worth a mail view
const MAX_BYTES: u64 = 16 * 1024 * 1024;

pub struct ImageFetcher {
    client: kiln_net::Client,
}

impl ImageFetcher {
    pub fn new() -> Self {
        let client = kiln_net::Client::new(kiln_net::Config {
            timeout: Some(std::time::Duration::from_secs(20)),
            connect_timeout: None,
            max_body: MAX_BYTES,
            // ureq's own
            user_agent: None,
            // Anything else is "refused non-web URL"
            web_only: true,
            // Any status comes back as a response; GPUI decides
            status_as_error: false,
        });
        ImageFetcher { client }
    }
}

impl HttpClient for ImageFetcher {
    fn user_agent(&self) -> Option<&http::HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(&self, req: Request<AsyncBody>) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let uri = req.uri().to_string();
        let client = self.client.clone();
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<Response<AsyncBody>> {
                let res = client.get(&uri, &[])?;
                Ok(Response::builder().status(res.status).body(AsyncBody::from(res.body))?)
            })();
            let _ = tx.send(result);
        });
        Box::pin(async move { rx.await.map_err(|_| anyhow::anyhow!("image fetch dropped"))? })
    }
}
