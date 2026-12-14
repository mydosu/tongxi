//! 应用内事件总线与状态通知合并。
//!
//! 运行状态事件只当「有变化」的通知，不带快照；前端收到后自己调 `<key>_status` 取最新快照。
//! 不把快照塞进事件：Tauri 的事件靠 WebView2 的 ExecuteScript 送进页面，每执行一次都漏一点内存、载荷越大漏得越多
//! （tauri#12724、wry#1489）。流式回复时一秒几十个、每个上 MB 的快照把 WebView 撑到过十几 GB；取快照走 invoke（fetch），不经过它。
//! 同一事件 100ms 内只发一次：通知不带数据、前端取到的总是最新的，合并掉不丢变化。

use serde::Serialize;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const COALESCE_WINDOW: Duration = Duration::from_millis(100);
const SUBSCRIBER_CAPACITY: usize = 256;

#[derive(Clone, Debug)]
pub struct BusEvent {
    pub name: &'static str,
    /// 预序列化 JSON 字符串；无载荷状态事件固定为 `"null"`。
    pub payload: Arc<str>,
}

#[derive(Default)]
pub struct EventBus {
    next_id: AtomicU64,
    subscribers: Mutex<Vec<(u64, SyncSender<BusEvent>)>>,
    pending_state: Mutex<HashSet<&'static str>>,
}

pub struct EventSubscription {
    id: u64,
    bus: Arc<EventBus>,
    rx: Receiver<BusEvent>,
}

impl EventBus {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn emit<T: Serialize + ?Sized>(&self, name: &'static str, payload: &T) {
        let Ok(json) = serde_json::to_string(payload) else {
            return;
        };
        let event = BusEvent {
            name,
            payload: Arc::from(json),
        };
        let mut subscribers = self.subscribers.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        subscribers.retain(|(_, tx)| !matches!(tx.try_send(event.clone()), Err(TrySendError::Disconnected(_))));
    }

    pub fn notify_state(self: &Arc<Self>, event: &'static str) {
        {
            let mut pending = self.pending_state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if !pending.insert(event) {
                return;
            }
        }
        let bus = Arc::downgrade(self);
        std::thread::spawn(move || {
            std::thread::sleep(COALESCE_WINDOW);
            let Some(bus) = bus.upgrade() else {
                return;
            };
            // 先摘掉再发：发之后的变化会另起一次通知，前端不会停在旧快照上。
            bus.pending_state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(event);
            bus.emit(event, &());
        });
    }

    pub fn subscribe(self: &Arc<Self>) -> EventSubscription {
        let (tx, rx) = sync_channel(SUBSCRIBER_CAPACITY);
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((id, tx));
        EventSubscription {
            id,
            bus: Arc::clone(self),
            rx,
        }
    }

    #[cfg(test)]
    fn subscriber_count(&self) -> usize {
        self.subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}

impl EventSubscription {
    pub fn recv(&self) -> Result<BusEvent, RecvError> {
        self.rx.recv()
    }

    #[cfg(test)]
    pub(crate) fn recv_timeout(&self, timeout: Duration) -> Result<BusEvent, std::sync::mpsc::RecvTimeoutError> {
        self.rx.recv_timeout(timeout)
    }

    #[cfg(test)]
    fn try_recv(&self) -> Result<BusEvent, std::sync::mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

impl Drop for EventSubscription {
    fn drop(&mut self) {
        self.bus
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|(id, _)| *id != self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{RecvTimeoutError, TryRecvError};
    use std::time::Instant;

    #[test]
    fn coalesces_same_state_event_within_100ms() {
        let bus = EventBus::new();
        let sub = bus.subscribe();
        for _ in 0..10 {
            bus.notify_state("codex-state");
        }
        let first = sub.recv_timeout(Duration::from_millis(500)).unwrap();
        assert_eq!(first.name, "codex-state");
        assert!(matches!(
            sub.recv_timeout(Duration::from_millis(180)),
            Err(RecvTimeoutError::Timeout)
        ));

        // 摘掉后再次 notify_state 应重新触发。
        bus.notify_state("codex-state");
        let second = sub.recv_timeout(Duration::from_millis(500)).unwrap();
        assert_eq!(second.name, "codex-state");
    }

    #[test]
    fn state_event_payload_is_null_and_typed_payloads_match_json() {
        let bus = EventBus::new();
        let sub = bus.subscribe();
        bus.notify_state("hermes-state");
        let state_event = sub.recv_timeout(Duration::from_millis(500)).unwrap();
        assert_eq!(state_event.name, "hermes-state");
        assert_eq!(&*state_event.payload, "null");

        let room = String::from("room-123");
        bus.emit("brain-state", &room);
        let brain_event = sub.recv().unwrap();
        assert_eq!(brain_event.name, "brain-state");
        assert_eq!(&*brain_event.payload, "\"room-123\"");
    }

    #[test]
    fn dropped_subscriber_stops_receiving() {
        let bus = EventBus::new();
        let sub1 = bus.subscribe();
        let sub2 = bus.subscribe();
        assert_eq!(bus.subscriber_count(), 2);

        drop(sub1);
        assert_eq!(bus.subscriber_count(), 1);

        bus.emit("brain-state", &"room-a");
        let ev = sub2.recv_timeout(Duration::from_millis(200)).unwrap();
        assert_eq!(ev.name, "brain-state");
        assert_eq!(&*ev.payload, "\"room-a\"");

        drop(sub2);
        assert_eq!(bus.subscriber_count(), 0);
        bus.emit("brain-state", &"room-b");
    }

    #[test]
    fn full_channel_does_not_block_emit() {
        let bus = EventBus::new();
        let slow = bus.subscribe();
        let start = Instant::now();
        for index in 0..(SUBSCRIBER_CAPACITY + 64) {
            bus.emit("brain-state", &index);
        }
        assert!(start.elapsed() < Duration::from_secs(1), "emit blocked on full channel");

        for expected in 0..SUBSCRIBER_CAPACITY {
            let ev = slow.try_recv().unwrap();
            assert_eq!(&*ev.payload, &expected.to_string());
        }
        assert!(matches!(slow.try_recv(), Err(TryRecvError::Empty)));

        // 满通道只跳过本次投递，不摘除订阅者；排空后仍可收后续事件。
        bus.emit("hud:active", &true);
        let after = slow.try_recv().unwrap();
        assert_eq!(after.name, "hud:active");
        assert_eq!(&*after.payload, "true");
    }
}
