//! 封面读取和缩图独立于播放器控制。请求与结果各只保留最新一份。
use super::Event;
use crate::cover::{self, Cover};
use std::sync::{Arc, mpsc::Sender};
use std::sync::{
    Mutex,
    mpsc::{SyncSender, TrySendError, sync_channel},
};
use windows::core::AgileReference;
use windows::{
    Storage::Streams::{Buffer, DataReader, IRandomAccessStreamReference, InputStreamOptions},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::Result,
};

struct Request {
    id: u64,
    reference: AgileReference<IRandomAccessStreamReference>,
    previous: Option<u64>,
}

pub(super) enum Image {
    Same,
    New(u64, Cover),
}

pub(super) fn decode(bytes: &[u8], previous: Option<u64>) -> Option<Image> {
    use std::hash::{DefaultHasher, Hasher};
    let mut hash = DefaultHasher::new();
    hash.write(bytes);
    let id = hash.finish();
    if Some(id) == previous {
        return Some(Image::Same);
    }
    cover::decode(bytes).map(|art| Image::New(id, art))
}

#[derive(Default)]
struct Slots {
    request: Option<Request>,
    result: Option<(u64, Option<Image>)>,
}

pub(super) struct Worker {
    slots: Arc<Mutex<Slots>>,
    wake: SyncSender<()>,
    id: u64,
}

impl Worker {
    pub fn new(notify: Sender<Event>) -> Self {
        let (wake, rx) = sync_channel(1);
        let shared = Arc::new(Mutex::new(Slots::default()));
        let slots = shared.clone();
        std::thread::spawn(move || {
            // SAFETY: 专用线程使用 WinRT MTA，跨线程只传递敏捷引用。
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                drop(rx);
                let mut slots = shared.lock().unwrap();
                if let Some(req) = slots.request.take() {
                    slots.result = Some((req.id, None));
                    let _ = notify.send(Event::Artwork);
                }
                return;
            }
            while rx.recv().is_ok() {
                let req = shared.lock().unwrap().request.take();
                let Some(req) = req else { continue };
                let image = req
                    .reference
                    .resolve()
                    .and_then(read_bytes)
                    .ok()
                    .and_then(|bytes| decode(&bytes, req.previous));
                let mut slots = shared.lock().unwrap();
                if slots.request.is_some() {
                    continue;
                }
                if slots.result.replace((req.id, image)).is_none()
                    && notify.send(Event::Artwork).is_err()
                {
                    break;
                }
            }
            unsafe {
                RoUninitialize();
            }
        });
        Self { slots, wake, id: 0 }
    }

    pub fn submit(
        &mut self,
        reference: &IRandomAccessStreamReference,
        previous: Option<u64>,
    ) -> Option<u64> {
        let reference = AgileReference::new(reference).ok()?;
        self.id = self.id.wrapping_add(1);
        self.slots.lock().unwrap().request = Some(Request {
            id: self.id,
            reference,
            previous,
        });
        match self.wake.try_send(()) {
            Ok(()) | Err(TrySendError::Full(_)) => Some(self.id),
            Err(TrySendError::Disconnected(_)) => None,
        }
    }
    pub fn take(&self) -> Option<(u64, Option<Image>)> {
        self.slots.lock().unwrap().result.take()
    }
}

pub(super) fn read_bytes(reference: IRandomAccessStreamReference) -> Result<Vec<u8>> {
    let stream = reference.OpenReadAsync()?.join()?;
    let result = (|| {
        let size = stream.Size()?;
        if !(1..=cover::MAX_BYTES).contains(&size) {
            return Ok(Vec::new());
        }
        let mut bytes = vec![0; size as usize];
        // 分块读取，避免为较大的封面再分配一整份等长的 WinRT 缓冲区。
        let capacity = (size as u32).min(128 * 1024);
        let buffer = Buffer::Create(capacity)?;
        let mut offset = 0;
        while offset < bytes.len() {
            let remaining = (bytes.len() - offset).min(capacity as usize);
            let data = stream
                .ReadAsync(&buffer, remaining as u32, InputStreamOptions::None)?
                .join()?;
            let count = data.Length()? as usize;
            if count == 0 || count > remaining {
                return Ok(Vec::new());
            }
            let reader = DataReader::FromBuffer(&data)?;
            let read = reader.ReadBytes(&mut bytes[offset..offset + count]);
            reader.Close()?;
            read?;
            offset += count;
        }
        Ok(bytes)
    })();
    stream.Close()?;
    result
}

#[cfg(test)]
#[path = "../../tests/unit/media.artwork.rs"]
mod tests;
