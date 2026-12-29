//! Turns a web page into a list of videos that can really be downloaded.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use reqwest::{Client, Url};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::failure::Failure;
use crate::job::Job;
use crate::link::VideoLink;
use crate::name::{stream_name, titled};
use crate::page::{self, Candidate, Page};
use crate::probe::{Link, probe};
use crate::state::public_url;
use crate::version::{Version, version};
use crate::{Error, Event, PageVideo};

const MAX_PAGE: u64 = 16 * 1024 * 1024;
/// A player inside a player inside the page.
const MAX_DEPTH: usize = 2;
const CHECKS_AT_ONCE: usize = 6;
/// How long to wait for other videos once the main one is known.
const GRACE: Duration = Duration::from_secs(1);
const CHECK_ATTEMPTS: u32 = 3;
const CHECK_PAUSE: Duration = Duration::from_millis(500);
const CHECK_TIMEOUT: Duration = Duration::from_secs(12);

/// A video that answered.
struct Checked {
    kbps: Option<u32>,
    video: PageVideo,
}

/// Which video each candidate belongs to, and which one the page is about.
struct Grouping {
    versions: Vec<Version>,
    videos: Vec<usize>,
    /// The only video, or the one that comes in clearly more versions.
    main: Option<usize>,
}

fn group(candidates: &[Candidate]) -> Grouping {
    let mut versions: Vec<Version> = candidates.iter().map(|c| version(&c.url)).collect();
    let sized = versions.iter().filter(|v| v.original_of.is_none());
    let sized: HashSet<String> = sized.map(|v| v.key.clone()).collect();
    for version in &mut versions {
        if let Some(key) = version.original_of.take_if(|key| sized.contains(key)) {
            version.key = key;
        }
    }
    let mut by_key: HashMap<&str, usize> = HashMap::new();
    let mut by_group: HashMap<usize, usize> = HashMap::new();
    let mut counts: Vec<usize> = Vec::new();
    let mut videos = Vec::new();
    for (candidate, version) in candidates.iter().zip(&versions) {
        let known = by_key.get(version.key.as_str()).copied();
        let known = known.or_else(|| by_group.get(&candidate.group).copied());
        let video = known.unwrap_or(counts.len());
        if video == counts.len() {
            counts.push(0);
        }
        counts[video] += 1;
        by_key.insert(&version.key, video);
        by_group.insert(candidate.group, video);
        videos.push(video);
    }
    let most = counts.iter().copied().max().unwrap_or(0);
    let mut leaders = (0..counts.len()).filter(|&v| counts[v] == most);
    let leader = leaders.next().filter(|_| leaders.next().is_none());
    let main = leader.filter(|_| most > 1 || counts.len() == 1);
    Grouping {
        versions,
        videos,
        main,
    }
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
                    video: PageVideo {
                        video: c.video.video + index * 1_000_000,
                        ..c.video
                    },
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
                return Ok(arrange(checked, self.options.preferences.max));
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

    /// Visits again the page of this link, and looks for the one to `address`.
    pub async fn new_link(&self, address: &str) -> Result<Option<Url>, Failure> {
        let Some(page) = &self.link.page else {
            return Ok(None);
        };
        let (page, _) = self.for_link(page)?.read_page(&page.url).await?;
        let mut urls = page.candidates.into_iter().map(|c| c.url);
        Ok(urls.find(|url| public_url(url) == address))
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
        let grouping = group(&candidates);
        let permits = Arc::new(Semaphore::new(CHECKS_AT_ONCE));
        let mut checks = JoinSet::new();
        let mut candidates: Vec<_> = candidates.into_iter().enumerate().collect();
        // The main video goes first, because the rest may not be waited for.
        candidates.sort_by_key(|(order, _)| grouping.main != Some(grouping.videos[*order]));
        let mut pending = grouping
            .videos
            .iter()
            .filter(|v| grouping.main == Some(**v))
            .count();
        for (order, candidate) in candidates {
            let title = candidate.title.as_deref().or(page_title);
            let stem = stream_name(&candidate.url);
            let video = grouping.videos[order];
            let main = grouping.main == Some(video);
            let Version { quality, kbps, .. } = grouping.versions[order];
            let name = title.map(|t| match quality {
                _ if !main => format!("{t} - {stem}"),
                Some(quality) => format!("{t} ({quality}p)"),
                None => t.to_owned(),
            });
            let label = match &candidate.title {
                Some(title) if *title != stem => format!("{title} - {stem}"),
                _ => stem,
            };
            let link = parent.found(candidate.url, address, name);
            let client = self.for_link(&link)?.client;
            let permits = permits.clone();
            let check = async move {
                let _permit = permits.acquire().await.expect("never closed");
                let result = answer(&client, &link.url).await?;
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
                    video,
                    quality,
                    main,
                    selected: false,
                };
                Some((order, Checked { kbps, video }))
            };
            checks.spawn(async move { (main, check.await) });
        }

        let mut results = Vec::new();
        let mut deadline = None;
        loop {
            let too_late = async {
                match deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            };
            let (main, result) = tokio::select! {
                () = self.cancel.cancelled() => return Err(Error::Cancelled.into()),
                () = too_late => break,
                next = checks.join_next() => match next {
                    Some(result) => result.expect("checks do not panic"),
                    None => break,
                },
            };
            pending -= usize::from(main);
            results.push(result);
            let has_main = || {
                results
                    .iter()
                    .flatten()
                    .any(|(_, c): &(_, Checked)| c.video.main)
            };
            if main && pending == 0 && has_main() {
                deadline = Some(Instant::now() + GRACE);
            }
        }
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

/// Checks a link, insisting a little if the problem looks temporary. Otherwise
/// a busy server would make qualities come and go from the menu.
async fn answer(client: &Client, url: &Url) -> Option<Link> {
    for attempt in 1..=CHECK_ATTEMPTS {
        let failure = match tokio::time::timeout(CHECK_TIMEOUT, probe(client, url)).await {
            Ok(Ok(link)) => return Some(link),
            Ok(Err(failure)) => failure,
            Err(_) => return None,
        };
        if !failure.is_transient() || attempt == CHECK_ATTEMPTS {
            return None;
        }
        let asked = match failure {
            Failure::Throttled { after, .. } => after,
            _ => None,
        };
        tokio::time::sleep(asked.unwrap_or(CHECK_PAUSE).min(4 * CHECK_PAUSE)).await;
    }
    None
}

/// Adds the extension to labels that are repeated, or else the folder, as in
/// "clip/360p".
fn tell_apart(found: &mut [Checked]) {
    let mut same: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, c) in found.iter().enumerate() {
        same.entry(c.video.label.clone()).or_default().push(i);
    }
    for (label, positions) in same.into_iter().filter(|(_, p)| p.len() > 1) {
        let extension = |i: usize| {
            let path = found[i].video.link.url.path();
            path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())
        };
        let extensions: Vec<_> = positions.iter().map(|&i| extension(i)).collect();
        let distinct: HashSet<_> = extensions.iter().collect();
        let enough = distinct.len() == positions.len() && !distinct.contains(&None);
        for (&i, extension) in positions.iter().zip(&extensions) {
            let video = &mut found[i].video;
            if let (true, Some(extension)) = (enough, extension) {
                video.label = format!("{label}.{extension}");
            } else if let Ok(folder) = video.link.url.join(".") {
                video.label = format!("{}/{label}", stream_name(&folder));
            }
        }
    }
}

/// Puts the main video first and the best version of each video before the
/// rest, and selects the first of all. Versions above `max` go last.
fn arrange(mut checked: Vec<Checked>, max: Option<u32>) -> Vec<PageVideo> {
    let mut order = HashMap::new();
    for c in &checked {
        let next = order.len();
        order.entry(c.video.video).or_insert(next);
    }
    // A file that does not tell its quality, next to smaller ones that do, is
    // the original they were made from.
    let mut largest: HashMap<usize, u64> = HashMap::new();
    for v in checked.iter().map(|c| &c.video) {
        if let (Some(_), Some(size)) = (v.quality, v.size) {
            let known = largest.entry(v.video).or_default();
            *known = size.max(*known);
        }
    }
    let is_original = |v: &PageVideo| {
        let others = largest.get(&v.video);
        max.is_none() && v.quality.is_none() && others.is_some_and(|&s| v.size > Some(s))
    };
    let rank = |c: &Checked| {
        let v = &c.video;
        let fits = max.is_none_or(|max| v.quality.is_none_or(|q| q <= max));
        let quality = v.quality.unwrap_or(0);
        (
            fits,
            is_original(v),
            // A stream without a fixed quality probably has them all.
            v.stream && v.quality.is_none(),
            if fits { quality } else { u32::MAX - quality },
            c.kbps,
            // At the same quality, one file is simpler than many pieces.
            !v.stream,
            v.size,
        )
    };
    checked.sort_by(|a, b| {
        let place = |c: &Checked| (!c.video.main, order[&c.video.video]);
        place(a).cmp(&place(b)).then_with(|| rank(b).cmp(&rank(a)))
    });
    checked[0].video.selected = true;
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
            video: group,
            quality: None,
            main: false,
            selected: false,
        };
        Checked { kbps: None, video }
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

        let mut list = vec![checked(1, 1, false), checked(1, 2, false)];
        list[1].video.link = "https://x.io/a.ogg".parse().unwrap();
        tell_apart(&mut list);
        let labels: Vec<_> = list.iter().map(|c| c.video.label.as_str()).collect();
        assert_eq!(labels, [".mp4", ".ogg"]);
    }

    #[test]
    fn prefers_the_best_version_of_the_first_video() {
        let first = |list, max| {
            let v: Vec<PageVideo> = arrange(list, max);
            assert!(v[0].selected && v[1..].iter().all(|v| !v.selected));
            (v[0].size.unwrap(), v[0].stream)
        };
        let list = vec![
            checked(1, 5, false),
            checked(1, 9, false),
            checked(2, 99, false),
        ];
        assert_eq!(first(list, None), (9, false));
        let list = vec![
            checked(1, 5, false),
            checked(1, 0, true),
            checked(2, 99, true),
        ];
        assert_eq!(first(list, None), (0, true));

        let qualities = || {
            let mut list = vec![
                checked(1, 240, false),
                checked(1, 1080, true),
                checked(1, 720, true),
            ];
            for c in &mut list {
                c.video.quality = c.video.size.map(|s| s as u32);
            }
            list
        };
        assert_eq!(first(qualities(), None).0, 1080);
        assert_eq!(first(qualities(), Some(800)).0, 720);
        assert_eq!(first(qualities(), Some(100)).0, 240);

        let with_original = || {
            let mut list = qualities();
            list.push(checked(1, 5000, false));
            list
        };
        assert_eq!(first(with_original(), None).0, 5000);
        assert_eq!(first(with_original(), Some(800)).0, 720);
    }

    #[test]
    fn finds_the_main_video() {
        let page = |paths: &[&str]| -> Grouping {
            let candidates: Vec<Candidate> = paths
                .iter()
                .enumerate()
                .map(|(group, path)| Candidate {
                    url: Url::parse(&format!("https://x.io/{path}")).unwrap(),
                    group,
                    title: None,
                })
                .collect();
            group(&candidates)
        };
        let g = page(&[
            "180P_9999.mp4",
            "240P_1234.mp4",
            "720P_1234.mp4/master.m3u8",
            "x.mp4",
        ]);
        assert_eq!((g.videos, g.main), (vec![0, 1, 1, 2], Some(1)));
        // A gallery has no main video.
        assert_eq!(page(&["one/360p.mp4", "two/360p.mp4"]).main, None);
        assert_eq!(page(&["only.mp4"]).main, Some(0));
    }
}
