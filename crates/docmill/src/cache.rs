//! Results on disk, named by the hash of everything that produced them.
//! Several servers can share one folder: files appear in one step and never change.

use crate::Job;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

pub struct Cache {
    dir: PathBuf,
    max_bytes: u64,
    /// Bytes written since the last clean-up.
    written: AtomicU64,
    serial: AtomicU64,
}

impl Cache {
    pub fn new(dir: PathBuf, max_bytes: u64) -> std::io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        // Start with a clean-up due after the first few writes.
        Ok(Self { dir, max_bytes, written: AtomicU64::new(max_bytes / 10), serial: AtomicU64::new(0) })
    }

    pub fn key(job: &Job, data: &[u8]) -> String {
        let mut h = Sha256::new();
        // A new version may give different output, so old results are not reused.
        h.update(env!("CARGO_PKG_VERSION"));
        // The file name only matters for its ending.
        let ext = job.name.as_deref().and_then(|n| n.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
        let options = serde_json::to_vec(&Job { name: ext, ..job.clone() }).unwrap_or_default();
        h.update((options.len() as u64).to_le_bytes());
        h.update(&options);
        h.update(data);
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.docmill"))
    }

    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        let path = self.path(key);
        let data = std::fs::read(&path).ok()?;
        // Mark it as recently used, so clean-ups remove it last.
        if let Ok(f) = std::fs::File::options().write(true).open(&path) {
            let _ = f.set_modified(SystemTime::now());
        }
        Some(data)
    }

    /// A cache that cannot be written to only costs speed, so errors are ignored.
    pub fn put(&self, key: &str, data: &[u8]) {
        let n = self.serial.fetch_add(1, Ordering::Relaxed);
        let tmp = self.dir.join(format!("{key}.{}-{n}.tmp", std::process::id()));
        if std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, self.path(key))).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        let written = self.written.fetch_add(data.len() as u64, Ordering::Relaxed) + data.len() as u64;
        if written > self.max_bytes / 10 {
            self.written.store(0, Ordering::Relaxed);
            self.clean();
        }
    }

    fn clean(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return };
        // Only touch files this cache made.
        let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "docmill"))
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                Some((m.modified().ok()?, m.len(), e.path()))
            })
            .collect();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        files.sort();
        for (_, len, path) in files {
            if total <= self.max_bytes {
                break;
            }
            if std::fs::remove_file(path).is_ok() {
                total -= len;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_results_and_removes_the_oldest() {
        let dir = std::env::temp_dir().join(format!("docmill-cache-{}", std::process::id()));
        let cache = Cache::new(dir.clone(), 1000).unwrap();
        std::fs::write(dir.join("other.txt"), "keep").unwrap();
        for i in 0..20 {
            cache.put(&format!("k{i:02}"), &[b'x'; 200]);
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert!(cache.get("k19").is_some());
        assert!(cache.get("k00").is_none());
        assert!(dir.join("other.txt").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keys_depend_on_options_but_not_on_the_name() {
        let job = Job { name: Some("a.csv".into()), ..Job::default() };
        let renamed = Job { name: Some("b.csv".into()), ..Job::default() };
        let other = Job { keep_boilerplate: true, ..job.clone() };
        assert_eq!(Cache::key(&job, b"x"), Cache::key(&renamed, b"x"));
        assert_ne!(Cache::key(&job, b"x"), Cache::key(&other, b"x"));
        assert_ne!(Cache::key(&job, b"x"), Cache::key(&job, b"y"));
    }
}
