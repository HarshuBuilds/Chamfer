//! Decode service: thread pool, read-ahead, seek cancellation, LRU frame cache.

use crate::backend::{MediaAsset, MediaBackend};
use crate::decode::{DecodeOpts, Frame};
use crate::error::MediaError;
use chamfer_time::{FrameRate, Tick};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

/// Cache key for decoded frames.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrameCacheKey {
    pub asset_hash: String,
    pub source_tick: Tick,
    pub proxy_level: u8,
    pub target_frame_rate: Option<FrameRate>,
}

impl FrameCacheKey {
    /// Build a key from an asset hash and decode request.
    #[must_use]
    pub fn new(
        asset_hash: impl Into<String>,
        source_tick: Tick,
        proxy_level: u8,
        opts: &DecodeOpts,
    ) -> Self {
        Self {
            asset_hash: asset_hash.into(),
            source_tick,
            proxy_level,
            target_frame_rate: opts.target_frame_rate,
        }
    }
}

/// Bounded LRU cache of decoded frames.
pub struct FrameCache {
    capacity: usize,
    entries: HashMap<FrameCacheKey, Arc<Frame>>,
    order: VecDeque<FrameCacheKey>,
}

impl FrameCache {
    /// Create a cache holding at most `capacity` frames (minimum 1).
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Look up a frame, marking it most-recently used.
    pub fn get(&mut self, key: &FrameCacheKey) -> Option<Arc<Frame>> {
        let frame = self.entries.get(key).cloned()?;
        if let Some(position) = self.order.iter().position(|existing| existing == key) {
            self.order.remove(position);
        }
        self.order.push_back(key.clone());
        Some(frame)
    }

    /// Insert a frame, evicting least-recently used frames when full.
    /// Returns how many entries were evicted.
    pub fn insert(&mut self, key: FrameCacheKey, frame: Arc<Frame>) -> usize {
        let mut evicted = 0;
        if self.entries.contains_key(&key) {
            if let Some(position) = self.order.iter().position(|existing| existing == &key) {
                self.order.remove(position);
            }
        }
        while self.entries.len() >= self.capacity && !self.order.is_empty() {
            if let Some(oldest) = self.order.pop_front() {
                if self.entries.remove(&oldest).is_some() {
                    evicted += 1;
                }
            }
        }
        self.entries.insert(key.clone(), frame);
        self.order.push_back(key);
        evicted
    }

    /// Number of cached frames.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when no frames are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Maximum number of frames held.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }
}

/// Counters tracked by the decode service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecodeStats {
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub decodes: u64,
    pub cancelled: u64,
    pub evictions: u64,
}

type Job = Box<dyn FnOnce() + Send + 'static>;

struct ThreadPool {
    sender: Option<Sender<Job>>,
    workers: Vec<JoinHandle<()>>,
    pending: Arc<(Mutex<usize>, Condvar)>,
}

impl ThreadPool {
    fn new(worker_count: usize) -> Self {
        let worker_count = worker_count.max(1);
        let (sender, receiver) = mpsc::channel::<Job>();
        let receiver = Arc::new(Mutex::new(receiver));
        let pending = Arc::new((Mutex::new(0usize), Condvar::new()));
        let mut workers = Vec::with_capacity(worker_count);
        for index in 0..worker_count {
            let receiver = Arc::clone(&receiver);
            let pending = Arc::clone(&pending);
            let handle = std::thread::Builder::new()
                .name(format!("chamfer-decode-{index}"))
                .spawn(move || loop {
                    let job = {
                        let guard = match receiver.lock() {
                            Ok(guard) => guard,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        guard.recv()
                    };
                    let Ok(job) = job else {
                        break;
                    };
                    job();
                    let (lock, condvar) = &*pending;
                    let mut count = match lock.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        condvar.notify_all();
                    }
                });
            if let Ok(handle) = handle {
                workers.push(handle);
            }
        }
        Self {
            sender: Some(sender),
            workers,
            pending,
        }
    }

    fn submit(&self, job: Job) -> bool {
        let Some(sender) = &self.sender else {
            return false;
        };
        let (lock, _) = &*self.pending;
        if let Ok(mut count) = lock.lock() {
            *count += 1;
        }
        if sender.send(job).is_err() {
            if let Ok(mut count) = lock.lock() {
                *count = count.saturating_sub(1);
            }
            return false;
        }
        true
    }

    fn flush(&self) {
        let (lock, condvar) = &*self.pending;
        let mut count = match lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        while *count > 0 {
            match condvar.wait(count) {
                Ok(guard) => count = guard,
                Err(poisoned) => count = poisoned.into_inner(),
            }
        }
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        self.sender.take();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

struct ServiceState {
    cache: Mutex<FrameCache>,
    stats: Mutex<DecodeStats>,
}

/// Shared decode service with a worker pool, read-ahead, cancellation, and
/// an LRU frame cache.
pub struct DecodeService {
    backend: Arc<dyn MediaBackend>,
    state: Arc<ServiceState>,
    generation: Arc<AtomicU64>,
    pool: Arc<ThreadPool>,
}

impl DecodeService {
    /// Build a decode service over a backend.
    #[must_use]
    pub fn new(backend: Arc<dyn MediaBackend>, workers: usize, cache_capacity: usize) -> Self {
        Self {
            backend,
            state: Arc::new(ServiceState {
                cache: Mutex::new(FrameCache::new(cache_capacity)),
                stats: Mutex::new(DecodeStats::default()),
            }),
            generation: Arc::new(AtomicU64::new(0)),
            pool: Arc::new(ThreadPool::new(workers)),
        }
    }

    /// Current cache counters.
    #[must_use]
    pub fn stats(&self) -> DecodeStats {
        self.state
            .stats
            .lock()
            .map_or_else(|poisoned| *poisoned.into_inner(), |guard| *guard)
    }

    /// Number of frames currently cached.
    #[must_use]
    pub fn cache_len(&self) -> usize {
        self.state
            .cache
            .lock()
            .map_or_else(|poisoned| poisoned.into_inner().len(), |guard| guard.len())
    }

    /// Wait until all queued and in-flight decodes finish.
    pub fn flush(&self) {
        self.pool.flush();
    }

    /// Invalidate in-flight requests (called when a seek restarts playback).
    pub fn cancel_pending(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    fn bump(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    fn record<F: FnOnce(&mut DecodeStats)>(&self, update: F) {
        if let Ok(mut stats) = self.state.stats.lock() {
            update(&mut stats);
        }
    }

    fn cache_get(&self, key: &FrameCacheKey) -> Option<Arc<Frame>> {
        let mut cache = match self.state.cache.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let hit = cache.get(key);
        drop(cache);
        if let Some(frame) = &hit {
            self.record(|stats| stats.cache_hits += 1);
            return Some(Arc::clone(frame));
        }
        self.record(|stats| stats.cache_misses += 1);
        None
    }

    fn cache_insert(&self, key: FrameCacheKey, frame: Arc<Frame>) {
        let evicted = {
            let mut cache = match self.state.cache.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            cache.insert(key, frame)
        };
        if evicted > 0 {
            self.record(|stats| stats.evictions += evicted as u64);
        }
    }

    /// Decode a frame synchronously for a seek.
    ///
    /// A concurrent newer request invalidates this one, in which case
    /// [`MediaError::Cancelled`] is returned and the frame is not cached.
    pub fn request_frame(
        &self,
        asset: &MediaAsset,
        asset_hash: &str,
        source_time: Tick,
        opts: &DecodeOpts,
    ) -> Result<Arc<Frame>, MediaError> {
        let generation = self.bump();
        let key = FrameCacheKey::new(asset_hash, source_time, 0, opts);
        if let Some(frame) = self.cache_get(&key) {
            return Ok(frame);
        }
        let frame = self.backend.decode_frame(asset, source_time, opts)?;
        self.record(|stats| stats.decodes += 1);
        if !self.is_current(generation) {
            self.record(|stats| stats.cancelled += 1);
            return Err(MediaError::Cancelled);
        }
        let frame = Arc::new(frame);
        self.cache_insert(key, Arc::clone(&frame));
        Ok(frame)
    }

    /// Decode a frame asynchronously on the worker pool.
    ///
    /// Returns the request generation. Any later request cancels this one; a
    /// stale decode reports [`MediaError::Cancelled`] and is never cached.
    pub fn request_frame_async<F>(
        &self,
        asset: MediaAsset,
        asset_hash: String,
        source_time: Tick,
        opts: DecodeOpts,
        callback: F,
    ) -> u64
    where
        F: FnOnce(Result<Arc<Frame>, MediaError>) + Send + 'static,
    {
        let generation = self.bump();
        let key = FrameCacheKey::new(asset_hash, source_time, 0, &opts);
        if let Some(frame) = self.cache_get(&key) {
            callback(Ok(frame));
            return generation;
        }
        let backend = Arc::clone(&self.backend);
        let state = Arc::clone(&self.state);
        let generation_state = Arc::clone(&self.generation);
        let slot: Arc<Mutex<Option<F>>> = Arc::new(Mutex::new(Some(callback)));
        let slot_for_job = Arc::clone(&slot);
        let submitted = self.pool.submit(Box::new(move || {
            let Some(callback) = slot_for_job.lock().ok().and_then(|mut guard| guard.take()) else {
                return;
            };
            if generation_state.load(Ordering::SeqCst) != generation {
                record_on(&state, |stats| stats.cancelled += 1);
                callback(Err(MediaError::Cancelled));
                return;
            }
            match backend.decode_frame(&asset, source_time, &opts) {
                Ok(frame) => {
                    record_on(&state, |stats| stats.decodes += 1);
                    if generation_state.load(Ordering::SeqCst) != generation {
                        record_on(&state, |stats| stats.cancelled += 1);
                        callback(Err(MediaError::Cancelled));
                        return;
                    }
                    let frame = Arc::new(frame);
                    let evicted = match state.cache.lock() {
                        Ok(mut cache) => cache.insert(key, Arc::clone(&frame)),
                        Err(poisoned) => poisoned.into_inner().insert(key, Arc::clone(&frame)),
                    };
                    if evicted > 0 {
                        record_on(&state, |stats| stats.evictions += evicted as u64);
                    }
                    callback(Ok(frame));
                }
                Err(err) => callback(Err(err)),
            }
        }));
        if !submitted {
            if let Some(callback) = slot.lock().ok().and_then(|mut guard| guard.take()) {
                callback(Err(MediaError::Cancelled));
            }
        }
        generation
    }

    /// Queue read-ahead decodes for upcoming frames. Already-cached frames are
    /// skipped. Prefetched frames do not cancel the active seek.
    pub fn prefetch(
        &self,
        asset: MediaAsset,
        asset_hash: &str,
        times: impl IntoIterator<Item = Tick>,
        opts: &DecodeOpts,
    ) {
        for source_time in times {
            let key = FrameCacheKey::new(asset_hash, source_time, 0, opts);
            {
                let cached = match self.state.cache.lock() {
                    Ok(mut cache) => cache.get(&key).is_some(),
                    Err(poisoned) => poisoned.into_inner().get(&key).is_some(),
                };
                if cached {
                    continue;
                }
            }
            let backend = Arc::clone(&self.backend);
            let state = Arc::clone(&self.state);
            let asset = asset.clone();
            let opts = opts.clone();
            self.pool.submit(Box::new(move || {
                if let Ok(frame) = backend.decode_frame(&asset, source_time, &opts) {
                    record_on(&state, |stats| stats.decodes += 1);
                    let evicted = match state.cache.lock() {
                        Ok(mut cache) => cache.insert(key, Arc::new(frame)),
                        Err(poisoned) => poisoned.into_inner().insert(key, Arc::new(frame)),
                    };
                    if evicted > 0 {
                        record_on(&state, |stats| stats.evictions += evicted as u64);
                    }
                }
            }));
        }
    }
}

fn record_on<F: FnOnce(&mut DecodeStats)>(state: &ServiceState, update: F) {
    if let Ok(mut stats) = state.stats.lock() {
        update(&mut stats);
    }
}
