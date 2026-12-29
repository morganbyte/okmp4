//! First contact with the server: what the URL is and how it can be fetched.

use reqwest::header::{self, HeaderMap};
use reqwest::{Client, Response, StatusCode, Url};

use crate::Error;
use crate::failure::Failure;
use crate::name::file_name;
use crate::sniff::{Kind, SNIFF_LEN, sniff};
use crate::stream::Protocol;

/// What a link turned out to be.
#[derive(Debug, Clone)]
pub(crate) enum Link {
    File(Remote),
    Stream { url: Url, protocol: Protocol },
}

#[derive(Debug, Clone)]
pub(crate) struct Remote {
    /// URL after redirects, used for the transfer itself.
    pub url: Url,
    pub total: Option<u64>,
    pub ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub name: String,
}

impl Remote {
    /// Value for `If-Range`. Weak entity tags are not allowed there.
    pub fn validator(&self) -> Option<&str> {
        self.etag
            .as_deref()
            .filter(|e| !e.starts_with("W/"))
            .or(self.last_modified.as_deref())
    }
}

pub(crate) async fn probe(client: &Client, url: &Url) -> Result<Link, Failure> {
    let mut response = client
        .get(url.clone())
        .header(header::RANGE, format!("bytes=0-{}", SNIFF_LEN - 1))
        .send()
        .await?;
    if response.status() == StatusCode::RANGE_NOT_SATISFIABLE {
        response = client.get(url.clone()).send().await?;
    }
    let status = response.status();
    if !status.is_success() {
        return Err(Failure::from_status(status, response.headers()));
    }

    let partial = (status == StatusCode::PARTIAL_CONTENT)
        .then(|| content_range(response.headers()))
        .flatten()
        .filter(|r| r.start == 0);
    let total = match &partial {
        Some(range) => range.total,
        None => content_length(response.headers()),
    };
    let ranges = partial.is_some() && total.is_some();
    let text = |name| {
        let value = response.headers().get(name)?;
        Some(String::from_utf8_lossy(value.as_bytes()).into_owned())
    };
    let etag = text(header::ETAG);
    let last_modified = text(header::LAST_MODIFIED);
    let content_type = text(header::CONTENT_TYPE);
    let disposition = text(header::CONTENT_DISPOSITION);
    let url = response.url().clone();

    let head = read_head(response).await?;
    let extension = match sniff(&head, content_type.as_deref()) {
        Kind::Media(extension) => extension,
        Kind::Hls => {
            let protocol = Protocol::Hls;
            return Ok(Link::Stream { url, protocol });
        }
        Kind::Dash => {
            let protocol = Protocol::Dash;
            return Ok(Link::Stream { url, protocol });
        }
        Kind::Html => {
            return Err(Error::Unsupported(
                "this link is a web page, not a video file; okmp4 needs a direct link for now",
            )
            .into());
        }
        Kind::Unknown => {
            return Err(Error::Unsupported("this link is not a video").into());
        }
    };
    Ok(Link::File(Remote {
        name: file_name(disposition.as_deref(), &url, extension),
        url,
        total,
        ranges,
        etag,
        last_modified,
    }))
}

async fn read_head(mut response: Response) -> Result<Vec<u8>, Error> {
    let mut head = Vec::new();
    while head.len() < SNIFF_LEN {
        match response.chunk().await? {
            Some(chunk) => head.extend_from_slice(&chunk),
            None => break,
        }
    }
    head.truncate(SNIFF_LEN);
    Ok(head)
}

pub(crate) fn content_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .parse()
        .ok()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ContentRange {
    pub start: u64,
    pub total: Option<u64>,
}

pub(crate) fn content_range(headers: &HeaderMap) -> Option<ContentRange> {
    let value = headers.get(header::CONTENT_RANGE)?.to_str().ok()?;
    let (range, total) = value.trim().strip_prefix("bytes ")?.split_once('/')?;
    Some(ContentRange {
        start: range.split_once('-')?.0.trim().parse().ok()?,
        total: total.trim().parse().ok(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_range() {
        let parse = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::CONTENT_RANGE, v.parse().unwrap());
            content_range(&h)
        };
        let range = |start, total| Some(ContentRange { start, total });
        assert_eq!(parse("bytes 0-99/1000"), range(0, Some(1000)));
        assert_eq!(parse("bytes 5-9/*"), range(5, None));
        assert_eq!(parse("bytes */1000"), None);
        assert_eq!(parse("items 0-1/2"), None);
    }
}
