use std::sync::Arc;

use reqwest::Url;
use reqwest::cookie::Jar;
use reqwest::header::HeaderMap;

use crate::Error;

/// Where a video is, plus what its server may want to know to deliver it.
///
/// Links typed by a person are parsed from text. Those found in a web page come
/// from [`Listing::Page`](crate::Listing::Page), and remember that page.
#[derive(Debug, Clone)]
pub struct VideoLink {
    pub(crate) url: Url,
    /// Site that led here. Only its origin, as browsers do between sites.
    pub(crate) referer: Option<Url>,
    /// Better name than the one in the URL, without extension.
    pub(crate) name: Option<String>,
    /// Page where it was found, to ask for a new link if this one is no use.
    pub(crate) page: Option<Box<VideoLink>>,
    /// Headers that the site expects with every request.
    pub(crate) headers: HeaderMap,
    /// Cookies set along the way. They are never written to disk.
    pub(crate) cookies: Arc<Jar>,
}

impl std::str::FromStr for VideoLink {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let url = Url::parse(text.trim()).map_err(|e| Error::InvalidUrl(e.to_string()))?;
        if !matches!(url.scheme(), "http" | "https") {
            let scheme = url.scheme();
            return Err(Error::InvalidUrl(format!(
                "unsupported scheme \"{scheme}\""
            )));
        }
        Ok(Self {
            url,
            referer: None,
            name: None,
            page: None,
            headers: HeaderMap::new(),
            cookies: Arc::default(),
        })
    }
}

impl VideoLink {
    /// A link found in the page at `from`.
    pub(crate) fn found(&self, url: Url, from: &Url, name: Option<String>) -> Self {
        Self {
            url,
            referer: from.join("/").ok(),
            name,
            page: Some(Box::new(Self {
                url: from.clone(),
                ..self.clone()
            })),
            headers: self.headers.clone(),
            cookies: self.cookies.clone(),
        }
    }
}
