//! 高频消息只保留尚未消费的最新值。普通按钮指令仍逐条发送。
use super::{Event, Update};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};

#[derive(Default)]
pub(crate) struct Updates(Mutex<Vec<Update>>);
impl Updates {
    pub(crate) fn push(&self, update: Update) -> bool {
        use Update::*;
        let mut queue = self.0.lock().unwrap();
        let wake = queue.is_empty();
        // 保留状态间的顺序，切歌时移除上一首的时间轴和歌词。
        queue.retain(|old| {
            !matches!(
                (&update, old),
                (Session(_), _)
                    | (Track(..), Progress(_) | Lyrics(_))
                    | (Art(_) | NoArt, Art(_) | NoArt)
            ) && std::mem::discriminant(old) != std::mem::discriminant(&update)
        });
        queue.push(update);
        wake
    }
    pub(crate) fn drain(&self) -> Vec<Update> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

// 每次按下滑块时新建，避免前一次拖动的延迟消息影响新的拖动。
#[derive(Clone)]
pub(crate) struct Slider(Arc<AtomicU8>);
impl Default for Slider {
    fn default() -> Self {
        Self(Arc::new(AtomicU8::new(Self::EMPTY)))
    }
}
impl Slider {
    const EMPTY: u8 = u8::MAX;
    pub(crate) fn change(&self, session: u64, percent: u8) -> Option<Event> {
        (self.0.swap(percent, Ordering::AcqRel) == Self::EMPTY)
            .then(|| Event::Slider(session, self.clone()))
    }

    pub(super) fn take(self) -> u8 {
        self.0.swap(Self::EMPTY, Ordering::AcqRel)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/media.mailbox.rs"]
mod tests;
