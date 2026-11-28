//! Bounded video send queue (Q3 in docs/VIDEO_PIPELINE.md).
//!
//! Producer: the encoder thread (sync [`VideoQueue::offer`]).
//! Consumer: the async transport writer ([`VideoQueue::next`]).
//!
//! Policy (a stale frame is worse than a dropped frame):
//! - Not full: enqueue.
//! - Full and the new AU is not a keyframe: drop it and enter
//!   "waiting for keyframe". The caller is told to force an IDR exactly once
//!   per episode ([`Offer::DroppedNeedKeyframe`]).
//! - While waiting: drop every non-key AU. A P-frame after a gap would decode
//!   against a missing reference and show corruption.
//! - A keyframe always gets in: if the queue is full it is flushed first,
//!   because everything queued is older than a self-contained frame.

use bridge_protocol::Frame;
use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::sync::Notify;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    Queued,
    /// Dropped; the caller should request a keyframe from the encoder.
    DroppedNeedKeyframe,
    /// Dropped while already waiting for a keyframe (already requested).
    DroppedWaitingForKey,
    /// The queue was closed.
    Closed,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct VideoQueueStats {
    pub queued: u64,
    pub dropped: u64,
    pub flushed_for_keyframe: u64,
    pub depth: usize,
    pub max_depth_seen: usize,
}

struct Inner {
    q: VecDeque<Frame>,
    waiting_for_key: bool,
    closed: bool,
    stats: VideoQueueStats,
}

pub struct VideoQueue {
    cap: usize,
    inner: Mutex<Inner>,
    notify: Notify,
}

impl VideoQueue {
    pub fn new(cap: usize) -> Self {
        assert!(cap > 0);
        VideoQueue {
            cap,
            inner: Mutex::new(Inner {
                q: VecDeque::with_capacity(cap),
                waiting_for_key: false,
                closed: false,
                stats: VideoQueueStats::default(),
            }),
            notify: Notify::new(),
        }
    }

    pub fn offer(&self, frame: Frame, is_keyframe: bool) -> Offer {
        let mut g = self.inner.lock().unwrap();
        if g.closed {
            return Offer::Closed;
        }
        if is_keyframe {
            if g.q.len() >= self.cap {
                let n = g.q.len() as u64;
                g.q.clear();
                g.stats.dropped += n;
                g.stats.flushed_for_keyframe += 1;
            }
            g.waiting_for_key = false;
        } else if g.waiting_for_key {
            g.stats.dropped += 1;
            return Offer::DroppedWaitingForKey;
        } else if g.q.len() >= self.cap {
            g.waiting_for_key = true;
            g.stats.dropped += 1;
            return Offer::DroppedNeedKeyframe;
        }
        g.q.push_back(frame);
        g.stats.queued += 1;
        g.stats.depth = g.q.len();
        g.stats.max_depth_seen = g.stats.max_depth_seen.max(g.q.len());
        drop(g);
        self.notify.notify_one();
        Offer::Queued
    }

    /// Next frame to send, or `None` once closed and drained.
    pub async fn next(&self) -> Option<Frame> {
        loop {
            {
                let mut g = self.inner.lock().unwrap();
                if let Some(f) = g.q.pop_front() {
                    g.stats.depth = g.q.len();
                    return Some(f);
                }
                if g.closed {
                    return None;
                }
            }
            self.notify.notified().await;
        }
    }

    pub fn close(&self) {
        self.inner.lock().unwrap().closed = true;
        self.notify.notify_waiters();
        self.notify.notify_one();
    }

    pub fn stats(&self) -> VideoQueueStats {
        self.inner.lock().unwrap().stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bridge_protocol::Channel;

    fn au(seq: u32) -> Frame {
        Frame::new(Channel::Video, 0, seq, 0, vec![seq as u8])
    }

    #[tokio::test]
    async fn drop_policy_with_stalled_consumer() {
        let q = VideoQueue::new(3);
        assert_eq!(q.offer(au(0), true), Offer::Queued);
        assert_eq!(q.offer(au(1), false), Offer::Queued);
        assert_eq!(q.offer(au(2), false), Offer::Queued);
        // Full: first drop asks for a keyframe, later ones don't repeat it.
        assert_eq!(q.offer(au(3), false), Offer::DroppedNeedKeyframe);
        assert_eq!(q.offer(au(4), false), Offer::DroppedWaitingForKey);
        // Consumer catches up a little; P-frames are still refused.
        assert_eq!(q.next().await.unwrap().header.seq, 0);
        assert_eq!(q.offer(au(5), false), Offer::DroppedWaitingForKey);
        // A keyframe always gets in and ends the waiting episode.
        assert_eq!(q.offer(au(6), true), Offer::Queued); // queue: 1 2 6
        assert_eq!(q.next().await.unwrap().header.seq, 1);
        assert_eq!(q.offer(au(7), false), Offer::Queued); // queue: 2 6 7
        assert_eq!(q.next().await.unwrap().header.seq, 2);
        assert_eq!(q.next().await.unwrap().header.seq, 6);
        assert_eq!(q.next().await.unwrap().header.seq, 7);
        let s = q.stats();
        assert_eq!(s.dropped, 3);
        assert_eq!(s.max_depth_seen, 3);
        assert_eq!(s.depth, 0);
    }

    #[tokio::test]
    async fn keyframe_flushes_when_full() {
        let q = VideoQueue::new(2);
        q.offer(au(0), true);
        q.offer(au(1), false);
        assert_eq!(q.offer(au(2), true), Offer::Queued);
        assert_eq!(q.next().await.unwrap().header.seq, 2);
        assert_eq!(q.stats().flushed_for_keyframe, 1);
    }

    #[tokio::test]
    async fn depth_never_exceeds_cap_under_slow_consumer() {
        use std::sync::Arc;
        use std::time::Duration;
        let q = Arc::new(VideoQueue::new(3));
        let qc = q.clone();
        let consumer = tokio::spawn(async move {
            let mut n = 0;
            while qc.next().await.is_some() {
                n += 1;
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            n
        });
        for i in 0..600u32 {
            q.offer(au(i), i % 60 == 0);
            tokio::time::sleep(Duration::from_micros(200)).await;
        }
        q.close();
        let received = consumer.await.unwrap();
        let s = q.stats();
        assert!(s.max_depth_seen <= 3);
        assert!(s.dropped > 0);
        assert_eq!(received as u64 + s.dropped, 600);
    }

    #[tokio::test]
    async fn close_wakes_consumer() {
        use std::sync::Arc;
        let q = Arc::new(VideoQueue::new(1));
        let qc = q.clone();
        let t = tokio::spawn(async move { qc.next().await });
        tokio::task::yield_now().await;
        q.close();
        assert!(t.await.unwrap().is_none());
        assert_eq!(q.offer(au(0), true), Offer::Closed);
    }
}
