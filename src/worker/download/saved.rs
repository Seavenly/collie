//! App-private Rex preview copies. Same header as Android ReadingCache:
//! big-endian u32, tab-separated UTF-8 fields, then the original bytes.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::PathBuf,
    time::SystemTime,
};

#[derive(Debug, Clone)]
pub struct Saved {
    pub root: PathBuf,
    pub server: String,
    pub label: String,
    pub force: bool,
}

impl Saved {
    fn file(&self, path: &str) -> PathBuf {
        let key = blake3::hash(format!("{}\n{path}", self.server).as_bytes());
        self.root.join("files").join(key.to_hex().as_str())
    }

    pub(super) fn lookup(&self, path: &str) -> Option<(String, Vec<u8>)> {
        if self.force {
            return None;
        }
        let mut file = File::open(self.file(path)).ok()?;
        let mut length = [0; 4];
        file.read_exact(&mut length).ok()?;
        let len = u32::from_be_bytes(length) as usize;
        if len > 16384 {
            return None;
        }
        let mut header = vec![0; len];
        file.read_exact(&mut header).ok()?;
        let header = std::str::from_utf8(&header).ok()?;
        let fields: Vec<_> = header.split('\t').collect();
        if fields.len() != 8
            || fields[0] != self.server
            || fields[2] != path
            || fields[4].is_empty()
        {
            return None;
        }
        let size = fields[5].parse::<u64>().ok()?;
        if size > super::LIMIT || file.metadata().ok()?.len() != 4 + len as u64 + size {
            return None;
        }
        let mut data = vec![0; size as usize];
        file.read_exact(&mut data).ok()?;
        Some((fields[4].to_owned(), data))
    }

    pub(super) fn reused(&self, path: &str, bytes: usize) {
        if let Ok(file) = File::open(self.file(path)) {
            let _ = file.set_modified(SystemTime::now());
        }
        let total = self.root.join("file-savings");
        let previous = fs::read_to_string(&total)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let _ = fs::write(total, previous.saturating_add(bytes as u64).to_string());
    }

    pub(super) fn store(&self, path: &str, version: &str, bytes: &[u8]) -> io::Result<()> {
        let mime = match image::guess_format(bytes) {
            Ok(image::ImageFormat::Png) => "image/png",
            Ok(image::ImageFormat::Jpeg) => "image/jpeg",
            _ if super::is_html(path) => "text/html",
            _ => "text/plain",
        };
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let size = bytes.len();
        let header = format!(
            "{}\t{}\t{path}\t{mime}\t{version}\t{size}\t{size}\t{now}",
            self.server, self.label
        );
        if header.len() > 16384 || header.split('\t').count() != 8 || version.is_empty() {
            return Ok(());
        }
        let dir = self.root.join("files");
        fs::create_dir_all(&dir)?;
        let temp = dir.join(format!("{}.tmp", uuid::Uuid::new_v4()));
        let result = (|| {
            let mut file = File::create_new(&temp)?;
            file.write_all(&(header.len() as u32).to_be_bytes())?;
            file.write_all(header.as_bytes())?;
            file.write_all(bytes)?;
            fs::rename(&temp, self.file(path))
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result?;
        let mut files = fs::read_dir(dir)?
            .flatten()
            .filter_map(|entry| {
                let meta = entry.metadata().ok()?;
                Some((meta.modified().ok()?, meta.len(), entry.path()))
            })
            .collect::<Vec<_>>();
        files.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.0));
        let mut total = 0;
        for (i, (_, len, path)) in files.into_iter().enumerate() {
            if i >= 128 || total + len > 20 * 1024 * 1024 {
                let _ = fs::remove_file(path);
            } else {
                total += len;
            }
        }
        Ok(())
    }
}
