//! Low disk space monitor. Runs for the life of the app (window open or
//! not), checks free space on the home volume, and when it runs low posts a
//! system notification listing what tools can rebuild. The engine does the
//! work; this only waits on replies.

use crate::Engine;
use freedom::model::bytes;
use freedom::proto::{Reply, Request};
use gpui::{App, AsyncApp, SystemNotification, SystemNotificationAction};
use std::time::Duration;

pub const TAG: &str = "freedom-low-space";
pub const REVIEW: &str = "review";

const FIRST_CHECK: Duration = Duration::from_secs(10);
const EVERY: Duration = Duration::from_secs(300);

/// Low means under 10% of the volume or under 20 GB, whichever is larger.
/// `FREEDOM_LOW_SPACE_GB` overrides the threshold (for testing).
fn threshold(total: u64) -> u64 {
    if let Some(gb) = std::env::var("FREEDOM_LOW_SPACE_GB").ok().and_then(|v| v.parse::<u64>().ok()) {
        return gb * 1_000_000_000;
    }
    (total / 10).max(20_000_000_000)
}

pub fn start(cx: &mut App) {
    let Some(home) = freedom::artifacts::home_dir() else { return };
    let engine = cx.global::<Engine>().0.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        // Notify once per low-space episode; re-arm when space recovers.
        let mut armed = true;
        cx.background_executor().timer(FIRST_CHECK).await;
        loop {
            if let Ok(Reply::Volume(Some(v))) = engine.call(Request::VolumeFor(home.clone())).await {
                let limit = threshold(v.total);
                log::info!("free {} on {}, low below {}", bytes(v.available), v.mount, bytes(limit));
                if v.available < limit && armed {
                    armed = false;
                    let body = match engine.call(Request::Report(home.clone())).await {
                        Ok(Reply::Report { total, top }) if total > 0 => {
                            let list: Vec<String> = top
                                .iter()
                                .map(|(p, s)| {
                                    let tail: Vec<_> = p.components().rev().take(2).collect();
                                    let short: std::path::PathBuf = tail.into_iter().rev().collect();
                                    format!("{} {}", short.display(), bytes(*s))
                                })
                                .collect();
                            format!("{} can be rebuilt by tools: {}", bytes(total), list.join(", "))
                        }
                        _ => "nothing that a tool can rebuild was found. open freedom to see the largest files.".to_string(),
                    };
                    log::info!("posting low-space notification: {body}");
                    cx.update(|cx| {
                        cx.show_system_notification(SystemNotification {
                            tag: TAG.into(),
                            title: format!("Low disk space: {} free", bytes(v.available)).into(),
                            body: body.into(),
                            actions: vec![SystemNotificationAction { id: REVIEW.into(), label: "Review".into() }],
                        });
                    });
                } else if v.available > limit + limit / 5 {
                    armed = true;
                }
            }
            cx.background_executor().timer(EVERY).await;
        }
    })
    .detach();
}
