//! The storage of a project in use, for tests, as a large import has it.
use nodecraft_format::{AssetStore, asset_source};
use std::sync::{Arc, Mutex, mpsc};

/// Media whose bytes come when the test says: storing it keeps the storage in use until then.
struct Slow(mpsc::SyncSender<()>, Mutex<mpsc::Receiver<()>>);
impl asset_source::AssetSource for Slow {
    fn byte_len(&self) -> u64 {
        1
    }
    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> Result<usize, nodecraft_types::Error> {
        if self.0.send(()).is_ok() {
            let _ = self.1.lock().unwrap().recv();
        }
        match buffer.first_mut() {
            Some(first) if offset == 0 => *first = b'x',
            _ => return Ok(0),
        }
        Ok(1)
    }
}

/// Keeps the storage in use until this is dropped.
pub(in crate::app) struct Hold {
    free: Option<mpsc::Sender<()>>,
    large: Option<std::thread::JoinHandle<Result<(), nodecraft_types::Error>>>,
}

impl Hold {
    pub(in crate::app) fn new(assets: &AssetStore) -> Self {
        let ((reading, started), (free, go_on)) = (mpsc::sync_channel(0), mpsc::channel::<()>());
        let mut store = assets.clone();
        let large = std::thread::spawn(move || {
            let source = asset_source::AssetRange::new(Arc::new(Slow(reading, go_on.into())), 0, 1).unwrap();
            store.import_stream(&source, &Default::default(), &Default::default()).map(|_| ())
        });
        started.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        Self { free: Some(free), large: Some(large) }
    }
}

impl Drop for Hold {
    /// The storage is free once this returns.
    fn drop(&mut self) {
        drop(self.free.take());
        let done = self.large.take().map(std::thread::JoinHandle::join);
        if !std::thread::panicking() {
            done.unwrap().unwrap().unwrap();
        }
    }
}
