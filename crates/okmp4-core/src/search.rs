//! Turns a web page into a list of videos that can really be downloaded.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::failure::Failure;
use crate::job::Job;
use crate::link::VideoLink;
use crate::name::{stream_name, titled};
use crate::page::{self, Candidate, Page};
use crate::probe::{Link, probe};
use crate::state::public_url;
use crate::{Error, Event, PageVideo};

const MAX_PAGE: u64 = 16 * 1024 * 1024;
/// A player inside a player inside the page.
const MAX_DEPTH: usize = 2;
const CHECKS_AT_ONCE: usize = 6;
const CHECK_TIMEOUT: Duration = Duration::from_secs(12);

/// A video that answered, with its group.
struct Checked {
    group: usize,
    video: PageVideo,
}

impl<F: Fn(Event)> Job<'_, F> {
    /// Lists the videos of a page. It is never empty, and exactly one video is
    /// marked as selected.
    pub async fn search(&self, url: &Url) -> Result<Vec<PageVideo>, Failure> {
        let mut pages = vec![VideoLink {
            url: url.clone(),
            ..self.link.clone()
        }];
        let mut visited = HashSet::from([url.clone()]);
        let mut title = None;
        let mut known_site = false;
        let mut refused = false;

        for depth in 0..=MAX_DEPTH {
            let mut frames = Vec::new();
            let mut checked = Vec::new();
            for (index, link) in pages.iter().enumerate() {
                let read = self.for_link(link)?.read_page(&link.url).await;
                let (page, address) = match read {
                    Ok(read) => read,
                    // A broken frame does not spoil the rest.
                    Err(Failure::Fatal(Error::Cancelled)) => return Err(Error::Cancelled.into()),
                    Err(_) if depth > 0 => continue,
                    Err(failure) => return Err(failure),
                };
                title = title.or(page.title);
                let candidates = page.candidates;
                refused |= !candidates.is_empty();
                let found = self
                    .check(link, &address, candidates, title.as_deref())
                    .await?;
                checked.extend(found.into_iter().map(|c| Checked {
                    group: c.group + index * 1_000_000,
                    ..c
                }));
                for frame in page.frames {
                    if page::is_known_site(&frame) {
                        known_site = true;
                    } else if visited.insert(frame.clone()) {
                        frames.push(link.found(frame, &address, None));
                    }
                }
            }
            if !checked.is_empty() {
                return Ok(choose(checked));
            }
            pages = frames;
        }
        Err(Error::Unsupported(if known_site {
            "this page shows a video from another site, such as YouTube, which okmp4 does not support yet"
        } else if refused {
            "the page has links to videos, but none of them can be downloaded"
        } else {
            "no video was found in this page; it may need a script to load, and okmp4 does not run them"
        })
        .into())
    }

    async fn read_page(&self, url: &Url) -> Result<(Page, Url), Failure> {
        let (data, address) = self.fetch(url, MAX_PAGE, false).await?;
        let page = page::read(&String::from_utf8_lossy(&data), &address);
        Ok((page, address))
    }

    /// Asks the servers which candidates are real.
    async fn check(
        &self,
        parent: &VideoLink,
        address: &Url,
        candidates: Vec<Candidate>,
        page_title: Option<&str>,
    ) -> Result<Vec<Checked>, Failure> {
        // Decided before checking, so that a server that fails today does not
        // change the names, which would prevent resuming.
        let several = candidates.windows(2).any(|w| w[0].group != w[1].group);
        let permits = Arc::new(Semaphore::new(CHECKS_AT_ONCE));
        let mut checks = JoinSet::new();
        for (order, candidate) in candidates.into_iter().enumerate() {
            let title = candidate.title.as_deref().or(page_title);
            let stem = stream_name(&candidate.url);
            let name = title.map(|t| match several {
                true => format!("{t} - {stem}"),
                false => t.to_owned(),
            });
            let label = match &candidate.title {
                Some(title) if *title != stem => format!("{title} - {stem}"),
                _ => stem,
            };
            let link = parent.found(candidate.url, address, name);
            let client = self.for_link(&link)?.client;
            let permits = permits.clone();
            checks.spawn(async move {
                let _permit = permits.acquire().await.expect("never closed");
                let check = probe(&client, &link.url);
                let result = tokio::time::timeout(CHECK_TIMEOUT, check)
                    .await
                    .ok()?
                    .ok()?;
                let (name, size, stream) = match result {
                    Link::File(remote) => (remote.name, remote.total, false),
                    Link::Stream { .. } => (stream_name(&link.url), None, true),
                    Link::Page { .. } => return None,
                };
                let name = match &link.name {
                    Some(title) if stream => title.clone(),
                    _ => name_for(&link, &name),
                };
                let video = PageVideo {
                    link,
                    name,
                    label,
                    size,
                    stream,
                    selected: false,
                };
                let group = candidate.group;
                Some((order, Checked { group, video }))
            });
        }
        let results = tokio::select! {
            () = self.cancel.cancelled() => return Err(Error::Cancelled.into()),
            results = checks.join_all() => results,
        };
        let mut found: Vec<_> = results.into_iter().flatten().collect();
        found.sort_by_key(|(order, _)| *order);

        // The same file often appears twice, from another server or with
        // another signature.
        let mut seen = HashSet::new();
        found.retain(|(_, c)| {
            let v = &c.video;
            let place = match v.size {
                Some(_) => v.label.clone(),
                None => public_url(&v.link.url),
            };
            seen.insert((place, v.size))
        });
        let mut found: Vec<Checked> = found.into_iter().map(|(_, checked)| checked).collect();
        tell_apart(&mut found);
        Ok(found)
    }
}

/// Adds the folder to labels that are repeated, such as "360p".
fn tell_apart(found: &mut [Checked]) {
    let mut count = HashMap::new();
    for c in found.iter() {
        *count.entry(c.video.label.clone()).or_insert(0) += 1;
    }
    for c in found.iter_mut().filter(|c| count[&c.video.label] > 1) {
        let folder = c.video.link.url.join(".").map(|u| stream_name(&u));
        if let Ok(folder) = folder {
            c.video.label = format!("{folder}/{}", c.video.label);
        }
    }
}

/// Marks the best version of the first video, which is the most reliable one.
fn choose(mut checked: Vec<Checked>) -> Vec<PageVideo> {
    let first = checked[0].group;
    let best = (0..checked.len())
        .filter(|&i| checked[i].group == first)
        .max_by_key(|&i| {
            let video = &checked[i].video;
            (video.stream, video.size, std::cmp::Reverse(i))
        });
    if let Some(i) = best {
        checked[i].video.selected = true;
    }
    checked.into_iter().map(|c| c.video).collect()
}

/// The name a file from a page will have on disk.
pub(crate) fn name_for(link: &VideoLink, own: &str) -> String {
    match &link.name {
        Some(title) => titled(title, own),
        None => own.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(group: usize, size: u64, stream: bool) -> Checked {
        let video = PageVideo {
            link: "https://x.io/a.mp4".parse().unwrap(),
            name: String::new(),
            label: String::new(),
            size: Some(size),
            stream,
            selected: false,
        };
        Checked { group, video }
    }

    #[test]
    fn repeated_labels_get_their_folder() {
        let mut list = vec![
            checked(1, 1, false),
            checked(2, 2, false),
            checked(3, 3, false),
        ];
        for (c, (url, label)) in list.iter_mut().zip([
            ("https://x.io/one/360p.mp4", "360p"),
            ("https://x.io/two/360p.mp4", "360p"),
            ("https://x.io/two/other.mp4", "other"),
        ]) {
            c.video.link = url.parse().unwrap();
            c.video.label = label.into();
        }
        tell_apart(&mut list);
        let labels: Vec<_> = list.iter().map(|c| c.video.label.as_str()).collect();
        assert_eq!(labels, ["one/360p", "two/360p", "other"]);
    }

    #[test]
    fn prefers_the_best_version_of_the_first_video() {
        let selected = |list| {
            let videos: Vec<PageVideo> = choose(list);
            videos.iter().position(|v| v.selected).unwrap()
        };
        let list = vec![
            checked(1, 5, false),
            checked(1, 9, false),
            checked(2, 99, false),
        ];
        assert_eq!(selected(list), 1);
        let list = vec![
            checked(1, 5, false),
            checked(1, 0, true),
            checked(2, 99, true),
        ];
        assert_eq!(selected(list), 1);
    }
}
