//! The macOS side: remote files are downloaded into a private folder, then pasted by path.
//!
//! macOS has no FUSE without a third-party kernel extension, so a remote copy is fetched in
//! full, in the background, as soon as the server lists it. Each file is read in ranges with a
//! few requests in flight, through the same request path the Linux filesystem uses.
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime};

use super::{Listing, NodeKind, ROOT, ReadReply, RemoteFiles, Shared, Tree};

/// Copies larger than this aren't downloaded: the remote computer may have copied a whole disk.
pub(in crate::session::clipboard) const MAX_DOWNLOAD: u64 = 4 << 30;
/// Bytes asked for in one request.
const CHUNK: u32 = 1 << 20;
/// Requests in flight per file, to hide the round trip to the server.
const IN_FLIGHT: usize = 4;
/// How long a request may go unanswered before the download is abandoned.
const TIMEOUT: Duration = Duration::from_secs(120);

/// This session's download folder under `$TMPDIR/relay`, removed when the session ends.
pub(super) struct Store {
    pub(super) path: PathBuf,
}

impl Store {
    pub(super) fn new(_shared: Arc<Shared>) -> io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        // `$TMPDIR` is private to the user on macOS. Canonical, so paths match what the
        // pasteboard reports back (`/private/var/folders/…`).
        let base = std::env::temp_dir().join("relay");
        fs::create_dir_all(&base)?;
        let base = base.canonicalize()?;
        remove_stale_folders(&base);
        let path = base.join(format!(
            "clipboard-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path)?;
        tracing::info!(path = %path.display(), "remote clipboard files download here");
        Ok(Self { path })
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Folders left by an instance that crashed.
fn remove_stale_folders(base: &Path) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = (name.to_str())
            .and_then(|n| n.strip_prefix("clipboard-"))
            .and_then(|n| n.split('-').next())
            .and_then(|pid| pid.parse::<i32>().ok());
        let Some(pid) = pid else { continue };
        if pid as u32 != std::process::id() && !alive(pid) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let found = unsafe { libc::kill(pid, 0) } == 0;
    found || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// A read's bytes, handed to the download waiting for them.
struct Reply(mpsc::Sender<io::Result<Vec<u8>>>);

impl ReadReply for Reply {
    fn data(self: Box<Self>, data: &[u8]) {
        let _ = self.0.send(Ok(data.to_vec()));
    }

    fn error(self: Box<Self>, errno: i32) {
        let _ = self.0.send(Err(io::Error::from_raw_os_error(errno)));
    }
}

enum Entry {
    Dir(PathBuf),
    File {
        path: PathBuf,
        ino: u64,
        size: u64,
        mtime: SystemTime,
    },
}

impl RemoteFiles {
    /// Downloads the files into a new numbered folder and returns the paths of its top-level
    /// entries, or `None` if the remote clipboard changed before they were complete. Blocks
    /// until the download ends.
    pub fn publish(&self, listing: &Listing) -> io::Result<Option<Vec<PathBuf>>> {
        let total: u64 = listing.files.iter().filter_map(|f| f.file_size).sum();
        if total > MAX_DOWNLOAD {
            return Err(io::Error::other(format!(
                "the copied files are too large to download ({:.1} GiB; the limit is {} GiB)",
                total as f64 / f64::from(1 << 30),
                MAX_DOWNLOAD >> 30
            )));
        }
        let root = self.mount_point()?;
        let (folder, names, entries) = {
            let mut state = self.shared.state.lock();
            if listing.serial != state.serial || listing.conn != state.conn {
                return Ok(None);
            }
            let (folder, names) = state.tree.add_copy(listing, SystemTime::now());
            let ino = (state.tree)
                .child(ROOT, OsStr::new(&folder))
                .expect("the copy's folder was just added");
            let mut entries = Vec::new();
            walk(&state.tree, ino, &PathBuf::new(), &mut entries);
            remove_dropped_copies(&root, &state.tree);
            (folder, names, entries)
        };

        let dir = root.join(&folder);
        tracing::debug!(
            entries = entries.len(),
            bytes = total,
            "downloading the remote computer's files"
        );
        let result = fs::create_dir_all(&dir).and_then(|()| {
            for entry in &entries {
                match entry {
                    Entry::Dir(path) => fs::create_dir_all(dir.join(path))?,
                    Entry::File {
                        path,
                        ino,
                        size,
                        mtime,
                    } => download(&self.shared, *ino, *size, *mtime, &dir.join(path))?,
                }
            }
            Ok(())
        });
        if let Err(error) = result {
            let _ = fs::remove_dir_all(&dir);
            return Err(error);
        }

        // Something else was copied on the remote computer meanwhile; that goes on the
        // clipboard instead.
        if listing.serial != self.shared.state.lock().serial {
            return Ok(None);
        }
        Ok(Some(names.iter().map(|name| dir.join(name)).collect()))
    }
}

/// Every folder and file under `ino`, parents first.
fn walk(tree: &Tree, ino: u64, path: &Path, entries: &mut Vec<Entry>) {
    let Some(NodeKind::Dir { children, .. }) = tree.nodes.get(&ino).map(|n| &n.kind) else {
        return;
    };
    for &child in children {
        let node = &tree.nodes[&child];
        let path = path.join(&node.name);
        match &node.kind {
            NodeKind::Dir { .. } => {
                entries.push(Entry::Dir(path.clone()));
                walk(tree, child, &path, entries);
            }
            NodeKind::File(file) => entries.push(Entry::File {
                path,
                ino: child,
                size: file.size,
                mtime: node.mtime,
            }),
        }
    }
}

/// Deletes the folders of copies the tree no longer keeps.
fn remove_dropped_copies(root: &Path, tree: &Tree) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if tree.child(ROOT, &entry.file_name()).is_none() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn download(
    shared: &Shared,
    ino: u64,
    size: u64,
    mtime: SystemTime,
    path: &Path,
) -> io::Result<()> {
    let mut file = File::create(path)?;
    let mut waiting = VecDeque::new();
    let mut next = 0u64;
    loop {
        while waiting.len() < IN_FLIGHT && next < size {
            let len = (size - next).min(u64::from(CHUNK)) as u32;
            let (tx, rx) = mpsc::channel();
            shared.read(ino, next, len, Box::new(Reply(tx)));
            waiting.push_back((len, rx));
            next += u64::from(len);
        }
        let Some((len, rx)) = waiting.pop_front() else {
            break;
        };
        let data = rx.recv_timeout(TIMEOUT).map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "the remote computer stopped sending the file",
            )
        })??;
        if data.len() != len as usize {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "a remote file ended before its listed size",
            ));
        }
        file.write_all(&data)?;
    }
    file.flush()?;
    let _ = file.set_modified(mtime);
    Ok(())
}

#[cfg(test)]
mod tests {
    use ironrdp_cliprdr::backend::ClipboardMessage;
    use ironrdp_cliprdr::pdu::{FileContentsFlags, FileContentsResponse};

    use super::super::tests::{dir, file, named};
    use super::*;
    use crate::session::SessionCmd;

    /// Downloads a copy, answering the requests the way a server would (including a short
    /// answer), with a file whose size had to be asked for.
    #[test]
    fn downloads_remote_files() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let remote = Arc::new(RemoteFiles::new(tx));
        let conn = remote.connect();
        remote.clipboard_changed();

        let contents: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        let files = [
            dir("dir"),
            named("dir\\data.bin"), // no size
            file("dir\\empty.txt", 0),
        ];
        assert!(remote.stage(&files, Some(9)).is_none());
        let Some(SessionCmd::Clipboard(ClipboardMessage::SendFileContentsRequest(size))) =
            rx.try_recv().ok()
        else {
            panic!("expected a size request");
        };
        let listing = remote
            .on_response(&FileContentsResponse::new_size_response(
                size.stream_id,
                contents.len() as u64,
            ))
            .expect("all sizes known");

        let downloader = std::thread::spawn({
            let remote = remote.clone();
            move || remote.publish(&listing)
        });
        let mut short = true;
        while !downloader.is_finished() {
            let Ok(SessionCmd::Clipboard(ClipboardMessage::SendFileContentsRequest(req))) =
                rx.try_recv()
            else {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            };
            assert_eq!(
                (req.index, req.flags, req.data_id),
                (1, FileContentsFlags::RANGE, Some(9))
            );
            let start = usize::try_from(req.position).unwrap();
            let mut end = (start + req.requested_size as usize).min(contents.len());
            if short && end - start > 10 {
                end = start + 10;
                short = false;
            }
            let data = contents[start..end].to_vec();
            remote.on_response(&FileContentsResponse::new_data_response(
                req.stream_id,
                data,
            ));
        }
        let paths = downloader.join().unwrap().unwrap().unwrap();
        assert_eq!(paths.len(), 1);
        assert!(remote.owns(&paths[0]));
        assert_eq!(std::fs::read(paths[0].join("data.bin")).unwrap(), contents);
        assert_eq!(std::fs::read(paths[0].join("empty.txt")).unwrap(), b"");

        // The folder goes with the session.
        remote.disconnect(conn);
        let store = paths[0].parent().unwrap().to_path_buf();
        drop(remote);
        assert!(!store.exists());
    }
}
