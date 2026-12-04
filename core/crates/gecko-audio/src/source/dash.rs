//! MPEG-DASH manifests (`.mpd`) into a segment [`Plan`].
//!
//! The best audio representation is picked (highest bandwidth, so lossless
//! FLAC/ALAC wins when offered). Supported addressing: `SegmentTemplate`
//! with `$Number$` or `$Time$` (and `SegmentTimeline`), `SegmentList`, and a
//! single file per representation (`SegmentBase` or a bare `BaseURL`),
//! which plays as a normal ranged HTTP stream. Live (`type="dynamic"`)
//! manifests with a timeline are refreshed. Adaptation sets with
//! `ContentProtection` are DRM and skipped.

use std::io;
use std::time::Duration;

use roxmltree::{Document, Node};

use super::segments::{Part, Plan as SegPlan};
use super::{agent, fetch, join_url};

/// What a manifest turns into.
#[derive(Debug)]
pub(crate) enum Plan {
    Segments(SegPlan),
    /// One file: play it with ranged HTTP.
    Single(String),
}

fn bad(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// ISO 8601 durations as DASH writes them (`PT4M3.5S`, `P1DT2H`).
#[must_use]
pub(crate) fn iso_duration_ms(s: &str) -> Option<u64> {
    let s = s.trim().strip_prefix('P')?;
    let (date, time) = s.split_once('T').unwrap_or((s, ""));
    let mut secs = 0f64;
    let mut num = String::new();
    for c in date.chars() {
        match c {
            'D' => {
                secs += num.parse::<f64>().ok()? * 86400.0;
                num.clear();
            }
            'Y' | 'M' | 'W' => return None,
            c => num.push(c),
        }
    }
    for c in time.chars() {
        let mult = match c {
            'H' => 3600.0,
            'M' => 60.0,
            'S' => 1.0,
            c => {
                num.push(c);
                continue;
            }
        };
        secs += num.parse::<f64>().ok()? * mult;
        num.clear();
    }
    Some(crate::convert::ms_from_secs(secs))
}

fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
}

fn children<'a, 'i: 'a>(n: Node<'a, 'i>, name: &'a str) -> impl Iterator<Item = Node<'a, 'i>> + 'a {
    n.children()
        .filter(move |c| c.is_element() && c.tag_name().name() == name)
}

fn base_url(n: Node, base: &str) -> String {
    match child(n, "BaseURL").and_then(|b| b.text()) {
        Some(t) => join_url(base, t),
        None => base.to_string(),
    }
}

/// `SegmentTemplate` attributes, inherited Period → `AdaptationSet` →
/// Representation.
#[derive(Default, Clone)]
struct Template {
    media: Option<String>,
    init: Option<String>,
    start_number: Option<u64>,
    timescale: Option<u64>,
    duration: Option<u64>,
    pto: Option<u64>,
    /// (t, d, r) from `SegmentTimeline`.
    timeline: Option<Vec<(Option<u64>, u64, i64)>>,
}

impl Template {
    fn merge(&mut self, n: Option<Node>) {
        let Some(n) = n else { return };
        let num = |k: &str| n.attribute(k).and_then(|v| v.parse().ok());
        if let Some(v) = n.attribute("media") {
            self.media = Some(v.into());
        }
        if let Some(v) = n.attribute("initialization") {
            self.init = Some(v.into());
        }
        self.start_number = num("startNumber").or(self.start_number);
        self.timescale = num("timescale").or(self.timescale);
        self.duration = num("duration").or(self.duration);
        self.pto = num("presentationTimeOffset").or(self.pto);
        if let Some(tl) = child(n, "SegmentTimeline") {
            self.timeline = Some(
                children(tl, "S")
                    .map(|s| {
                        (
                            s.attribute("t").and_then(|v| v.parse().ok()),
                            s.attribute("d").and_then(|v| v.parse().ok()).unwrap_or(0),
                            s.attribute("r").and_then(|v| v.parse().ok()).unwrap_or(0),
                        )
                    })
                    .collect(),
            );
        }
    }
}

/// Fill `$RepresentationID$`, `$Number%05d$`, `$Time$`, `$Bandwidth$`.
fn expand_template(template: &str, rep_id: &str, bandwidth: u64, number: u64, time: u64) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find('$') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let tag = &after[..j];
        let (name, fmt) = tag.split_once('%').unwrap_or((tag, ""));
        let width: usize = fmt
            .trim_start_matches('0')
            .trim_end_matches('d')
            .parse()
            .unwrap_or(0);
        let pad = |v: u64| format!("{v:0width$}");
        match name {
            "" => out.push('$'),
            "RepresentationID" => out.push_str(rep_id),
            "Number" => out.push_str(&pad(number)),
            "Time" => out.push_str(&pad(time)),
            "Bandwidth" => out.push_str(&pad(bandwidth)),
            other => {
                out.push('$');
                out.push_str(other);
                out.push('$');
            }
        }
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    out
}

fn is_audio(set: Node, rep: Node) -> bool {
    let attr = |k: &str| {
        rep.attribute(k)
            .or(set.attribute(k))
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    set.attribute("contentType") == Some("audio")
        || attr("mimeType").starts_with("audio/")
        || (!attr("codecs").is_empty()
            && [
                "mp4a", "flac", "fLaC", "alac", "opus", "mp3", "ec-3", "ac-3",
            ]
            .iter()
            .any(|c| attr("codecs").contains(&c.to_ascii_lowercase()))
            && !attr("mimeType").starts_with("video/"))
}

/// The representation to play: the highest-bandwidth unprotected audio one.
struct Pick<'a, 'i> {
    bandwidth: u64,
    set: Node<'a, 'i>,
    rep: Node<'a, 'i>,
}

fn pick_representation<'a, 'i>(period: Node<'a, 'i>) -> io::Result<Pick<'a, 'i>> {
    let mut best: Option<Pick> = None;
    let mut protected = false;
    for set in children(period, "AdaptationSet") {
        for rep in children(set, "Representation") {
            if !is_audio(set, rep) {
                continue;
            }
            if child(set, "ContentProtection").is_some()
                || child(rep, "ContentProtection").is_some()
            {
                protected = true;
                continue;
            }
            let bandwidth = rep
                .attribute("bandwidth")
                .and_then(|b| b.parse().ok())
                .unwrap_or(0);
            if best.as_ref().is_none_or(|b| bandwidth > b.bandwidth) {
                best = Some(Pick {
                    bandwidth,
                    set,
                    rep,
                });
            }
        }
    }
    best.ok_or_else(|| {
        if protected {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "this stream is DRM protected; play it in the service's own app",
            )
        } else {
            bad("the manifest has no audio")
        }
    })
}

/// Segments of a `SegmentTemplate` with `media`, from its timeline or its
/// fixed duration.
fn template_parts(
    tpl: &Template,
    media: &str,
    rbase: &str,
    rep_id: &str,
    bandwidth: u64,
    period_ms: Option<u64>,
) -> io::Result<Vec<Part>> {
    let timescale = tpl.timescale.unwrap_or(1).max(1);
    let start_number = tpl.start_number.unwrap_or(1);
    let url = |number: u64, time: u64| {
        join_url(
            rbase,
            &expand_template(media, rep_id, bandwidth, number, time),
        )
    };
    let init = tpl.init.as_ref().map(|i| {
        Box::new(Part::new(
            join_url(
                rbase,
                &expand_template(i, rep_id, bandwidth, start_number, 0),
            ),
            0,
            0,
        ))
    });
    let ms = |ticks: u64| ticks * 1000 / timescale;
    let mut parts = Vec::new();
    let mut push = |number: u64, time: u64, ticks: u64| {
        let mut p = Part::new(url(number, time), ms(ticks), number);
        p.init.clone_from(&init);
        parts.push(p);
    };
    if let Some(tl) = &tpl.timeline {
        let mut t = 0u64;
        let mut n = start_number;
        for (i, &(st, d, r)) in tl.iter().enumerate() {
            if let Some(st) = st {
                t = st;
            }
            // r = -1: repeat until the next S (or the period's end).
            let repeats = if r < 0 {
                let until = tl
                    .get(i + 1)
                    .and_then(|s| s.0)
                    .or_else(|| period_ms.map(|p| p * timescale / 1000 + tpl.pto.unwrap_or(0)));
                match until {
                    Some(u) if d > 0 => u.saturating_sub(t).div_ceil(d).saturating_sub(1),
                    _ => 0,
                }
            } else {
                r.unsigned_abs()
            };
            for _ in 0..=repeats {
                push(n, t, d);
                t += d;
                n += 1;
            }
        }
    } else if let Some(d) = tpl.duration.filter(|d| *d > 0) {
        let total = period_ms
            .ok_or_else(|| bad("live DASH without a segment timeline isn't supported yet"))?;
        let count = (total * timescale).div_ceil(d * 1000);
        for k in 0..count {
            push(start_number + k, k * d, d);
        }
        if let Some(last) = parts.last_mut() {
            let rest = total.saturating_sub(ms(d) * (count - 1));
            last.duration_ms = rest.min(ms(d)).max(1);
        }
    } else {
        return Err(bad("segment template without durations"));
    }
    Ok(parts)
}

/// Segments of a `SegmentList`: explicit URLs or byte ranges of one file.
fn list_parts(list: Node, rbase: &str) -> Vec<Part> {
    let num = |k: &str| list.attribute(k).and_then(|v| v.parse::<u64>().ok());
    let timescale = num("timescale").unwrap_or(1).max(1);
    let d = num("duration").unwrap_or(0);
    let url = |n: Node, k: &str| {
        n.attribute(k)
            .map_or_else(|| rbase.to_string(), |u| join_url(rbase, u))
    };
    let init = child(list, "Initialization").map(|i| {
        let mut p = Part::new(url(i, "sourceURL"), 0, 0);
        p.range = i.attribute("range").and_then(range);
        Box::new(p)
    });
    children(list, "SegmentURL")
        .zip(1u64..)
        .map(|(s, number)| {
            let mut p = Part::new(url(s, "media"), d * 1000 / timescale, number);
            p.range = s.attribute("mediaRange").and_then(range);
            p.init.clone_from(&init);
            p
        })
        .collect()
}

fn segments(parts: Vec<Part>) -> Plan {
    Plan::Segments(SegPlan {
        parts,
        refresh: None,
        refresh_every: Duration::from_secs(2),
    })
}

/// Parse a manifest fetched from `url`.
///
/// # Errors
/// If the MPD isn't valid XML or has no playable audio representation.
pub(crate) fn parse(text: &str, url: &str) -> io::Result<Plan> {
    parse_mpd(text, url).map(|(plan, _)| plan)
}

/// [`parse`], and whether the manifest is live (`type="dynamic"`).
fn parse_mpd(text: &str, url: &str) -> io::Result<(Plan, bool)> {
    let doc = Document::parse(text).map_err(|e| bad(format!("manifest is not valid XML: {e}")))?;
    let mpd = doc.root_element();
    if mpd.tag_name().name() != "MPD" {
        return Err(bad("not a DASH manifest"));
    }
    let live = mpd.attribute("type") == Some("dynamic");
    let total_ms = mpd
        .attribute("mediaPresentationDuration")
        .and_then(iso_duration_ms);
    let base = base_url(mpd, url);
    let period = children(mpd, "Period")
        .next()
        .ok_or_else(|| bad("manifest has no period"))?;
    let period_ms = period
        .attribute("duration")
        .and_then(iso_duration_ms)
        .or(total_ms);
    let pbase = base_url(period, &base);

    let Pick {
        bandwidth,
        set,
        rep,
    } = pick_representation(period)?;
    let rbase = base_url(rep, &base_url(set, &pbase));
    let rep_id = rep.attribute("id").unwrap_or("");

    let mut tpl = Template::default();
    tpl.merge(child(period, "SegmentTemplate"));
    tpl.merge(child(set, "SegmentTemplate"));
    tpl.merge(child(rep, "SegmentTemplate"));

    let plan = if let Some(media) = &tpl.media {
        segments(template_parts(
            &tpl, media, &rbase, rep_id, bandwidth, period_ms,
        )?)
    } else if let Some(list) = child(rep, "SegmentList").or_else(|| child(set, "SegmentList")) {
        segments(list_parts(list, &rbase))
    } else if live {
        return Err(bad("this live manifest has no segments Gecko can follow"));
    } else {
        Plan::Single(rbase)
    };
    Ok((plan, live))
}

fn range(s: &str) -> Option<(u64, u64)> {
    let (a, b) = s.split_once('-')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// Fetch and parse `url`. Live manifests with a timeline refresh.
///
/// # Errors
/// If the MPD can't be fetched or parsed.
pub(crate) fn plan(url: &str, headers: &[(String, String)]) -> io::Result<Plan> {
    let text = String::from_utf8(fetch(&agent(), url, headers, None)?)
        .map_err(|_| bad("manifest is not text"))?;
    let (mut plan, live) = parse_mpd(&text, url)?;
    if let (true, Plan::Segments(p)) = (live, &mut plan) {
        let url = url.to_string();
        let headers = headers.to_vec();
        p.refresh = Some(Box::new(move || {
            let text = String::from_utf8(fetch(&agent(), &url, &headers, None)?)
                .map_err(|_| bad("manifest is not text"))?;
            match parse(&text, &url)? {
                Plan::Segments(p) => Ok(p.parts),
                Plan::Single(_) => Ok(Vec::new()),
            }
        }));
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(iso_duration_ms("PT4M3.5S"), Some(243_500));
        assert_eq!(iso_duration_ms("PT1H"), Some(3_600_000));
        assert_eq!(iso_duration_ms("P1DT1S"), Some(86_401_000));
        assert_eq!(iso_duration_ms("4M"), None);
    }

    #[test]
    fn templates_expand() {
        assert_eq!(
            expand_template("$RepresentationID$/seg-$Number%05d$.m4s", "flac", 1, 42, 0),
            "flac/seg-00042.m4s"
        );
        assert_eq!(
            expand_template("t$Time$-$$-$Bandwidth$", "a", 96000, 1, 1234),
            "t1234-$-96000"
        );
    }

    const MPD: &str = r#"<?xml version="1.0"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT10S">
  <BaseURL>https://cdn.example.com/album/</BaseURL>
  <Period>
    <AdaptationSet contentType="video" mimeType="video/mp4">
      <Representation id="v" bandwidth="5000000" codecs="avc1"/>
    </AdaptationSet>
    <AdaptationSet mimeType="audio/mp4">
      <ContentProtection schemeIdUri="urn:uuid:edef8ba9"/>
      <Representation id="drm" bandwidth="9000000" codecs="mp4a.40.2"/>
    </AdaptationSet>
    <AdaptationSet mimeType="audio/mp4">
      <SegmentTemplate timescale="44100" initialization="$RepresentationID$/init.mp4" media="$RepresentationID$/$Number$.m4s" startNumber="1" duration="176400"/>
      <Representation id="aac" bandwidth="320000" codecs="mp4a.40.2"/>
      <Representation id="flac" bandwidth="1411000" codecs="flac"/>
    </AdaptationSet>
  </Period>
</MPD>"#;

    #[test]
    fn picks_lossless_and_lists_segments() {
        let Plan::Segments(p) = parse(MPD, "https://x/m.mpd").unwrap() else {
            panic!("segments")
        };
        // 10 s in 4 s segments: 4, 4, 2.
        assert_eq!(p.parts.len(), 3);
        assert_eq!(p.parts[0].url, "https://cdn.example.com/album/flac/1.m4s");
        assert_eq!(
            p.parts[0].init.as_ref().unwrap().url,
            "https://cdn.example.com/album/flac/init.mp4"
        );
        assert_eq!(p.parts[2].duration_ms, 2000);
        assert_eq!(p.total_ms(), 10_000);
    }

    #[test]
    fn timelines_lists_and_single_files() {
        let tl = r#"<MPD type="static" mediaPresentationDuration="PT6S"><Period><AdaptationSet contentType="audio">
            <SegmentTemplate timescale="1000" media="a/$Time$.m4s" initialization="a/i.mp4"><SegmentTimeline><S t="0" d="2000" r="1"/><S d="2000"/></SegmentTimeline></SegmentTemplate>
            <Representation id="a" bandwidth="1"/></AdaptationSet></Period></MPD>"#;
        let Plan::Segments(p) = parse(tl, "https://h/x/m.mpd").unwrap() else {
            panic!()
        };
        let urls: Vec<_> = p.parts.iter().map(|p| p.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://h/x/a/0.m4s",
                "https://h/x/a/2000.m4s",
                "https://h/x/a/4000.m4s"
            ]
        );

        let list = r#"<MPD><Period><AdaptationSet mimeType="audio/mp4"><Representation id="r" bandwidth="1">
            <BaseURL>track.mp4</BaseURL>
            <SegmentList timescale="1000" duration="5000"><Initialization range="0-799"/><SegmentURL mediaRange="800-1999"/><SegmentURL mediaRange="2000-2999"/></SegmentList>
            </Representation></AdaptationSet></Period></MPD>"#;
        let Plan::Segments(p) = parse(list, "https://h/m.mpd").unwrap() else {
            panic!()
        };
        assert_eq!(p.parts.len(), 2);
        assert_eq!(p.parts[1].range, Some((2000, 2999)));
        assert_eq!(p.parts[0].init.as_ref().unwrap().range, Some((0, 799)));
        assert_eq!(p.parts[0].url, "https://h/track.mp4");

        let single = r#"<MPD><Period><AdaptationSet mimeType="audio/mp4"><Representation id="r" bandwidth="1"><BaseURL>song.m4a</BaseURL><SegmentBase indexRange="0-100"/></Representation></AdaptationSet></Period></MPD>"#;
        let Plan::Single(u) = parse(single, "https://h/d/m.mpd").unwrap() else {
            panic!("a SegmentBase stream is one file");
        };
        assert_eq!(u, "https://h/d/song.m4a");
        let drm = r#"<MPD><Period><AdaptationSet mimeType="audio/mp4"><ContentProtection/><Representation id="r" bandwidth="1"/></AdaptationSet></Period></MPD>"#;
        assert_eq!(
            parse(drm, "https://h/").unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
