//! The Linux side: remote files served from a read-only FUSE filesystem.
use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use fuser::{
    AccessFlags, Errno, FileAttr, FileHandle, FileType, Filesystem, FopenFlags, Generation,
    INodeNo, KernelConfig, LockOwner, MountOption, OpenAccMode, OpenFlags, ReplyAttr, ReplyData,
    ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyOpen, Request,
};

use super::{NodeKind, ReadReply, Shared, Tree};

/// Listed entries never change, so the kernel may cache them.
const TTL: Duration = Duration::from_secs(60);
/// Larger reads mean fewer round trips to the server.
const MAX_READAHEAD: u32 = 1 << 20;

impl ReadReply for ReplyData {
    fn data(self: Box<Self>, data: &[u8]) {
        ReplyData::data(*self, data);
    }

    fn error(self: Box<Self>, errno: i32) {
        ReplyData::error(*self, Errno::from_i32(errno));
    }
}

fn file_type(is_dir: bool) -> FileType {
    if is_dir {
        FileType::Directory
    } else {
        FileType::RegularFile
    }
}

pub(super) struct Mount {
    pub(super) path: PathBuf,
    session: Option<fuser::BackgroundSession>,
}

impl Mount {
    pub(super) fn new(shared: Arc<Shared>) -> std::io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(std::env::temp_dir)
            .join("relay");
        std::fs::create_dir_all(&base)?;
        remove_stale_mounts(&base);
        let path = base.join(format!(
            "clipboard-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path)?;
        let owner = std::fs::metadata(&path)?;

        let mut config = fuser::Config::default();
        config.mount_options = vec![
            MountOption::RO,
            MountOption::NoDev,
            MountOption::NoSuid,
            MountOption::NoExec,
            MountOption::FSName("relay".into()),
            MountOption::Subtype("clipboard".into()),
        ];
        let fs = Fs {
            shared,
            uid: owner.uid(),
            gid: owner.gid(),
        };
        match fuser::spawn_mount(fs, &path, &config) {
            Ok(session) => {
                tracing::info!(path = %path.display(), "mounted remote clipboard files");
                Ok(Self {
                    path,
                    session: Some(session),
                })
            }
            Err(e) => {
                let _ = std::fs::remove_dir(&path);
                Err(e)
            }
        }
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        // Unmounts (lazily, so an open file doesn't keep it).
        drop(self.session.take());
        let _ = std::fs::remove_dir(&self.path);
    }
}

/// Mounts left by an instance that crashed answer everything with ENOTCONN until unmounted.
fn remove_stale_mounts(base: &Path) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = (name.to_str())
            .and_then(|n| n.strip_prefix("clipboard-"))
            .and_then(|n| n.split('-').next())
            .and_then(|pid| pid.parse::<u32>().ok());
        let Some(pid) = pid else { continue };
        if pid == std::process::id() || Path::new(&format!("/proc/{pid}")).exists() {
            continue;
        }
        let path = entry.path();
        if std::fs::remove_dir(&path).is_err() {
            let _ = std::process::Command::new("fusermount3")
                .args(["-u", "-z", "-q"])
                .arg(&path)
                .stderr(std::process::Stdio::null())
                .status();
            let _ = std::fs::remove_dir(&path);
        }
    }
}

struct Fs {
    shared: Arc<Shared>,
    uid: u32,
    gid: u32,
}

impl Fs {
    fn attr(&self, tree: &Tree, ino: u64) -> Option<FileAttr> {
        let node = tree.nodes.get(&ino)?;
        let (size, perm, nlink) = match &node.kind {
            NodeKind::Dir { .. } => (0, 0o555, 2),
            NodeKind::File(file) => (file.size, 0o444, 1),
        };
        Some(FileAttr {
            ino: INodeNo(ino),
            size,
            blocks: size.div_ceil(512),
            atime: node.mtime,
            mtime: node.mtime,
            ctime: node.mtime,
            crtime: node.mtime,
            kind: file_type(node.is_dir()),
            perm,
            nlink,
            uid: self.uid,
            gid: self.gid,
            rdev: 0,
            blksize: 128 * 1024,
            flags: 0,
        })
    }
}

impl Filesystem for Fs {
    fn init(&mut self, _req: &Request, config: &mut KernelConfig) -> std::io::Result<()> {
        if let Err(max) = config.set_max_readahead(MAX_READAHEAD) {
            let _ = config.set_max_readahead(max);
        }
        Ok(())
    }

    fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let state = self.shared.state.lock();
        let attr = (state.tree.child(parent.0, name)).and_then(|ino| self.attr(&state.tree, ino));
        match attr {
            Some(attr) => reply.entry(&TTL, &attr, Generation(0)),
            None => reply.error(Errno::ENOENT),
        }
    }

    fn getattr(&self, _req: &Request, ino: INodeNo, _fh: Option<FileHandle>, reply: ReplyAttr) {
        let state = self.shared.state.lock();
        match self.attr(&state.tree, ino.0) {
            Some(attr) => reply.attr(&TTL, &attr),
            None => reply.error(Errno::ENOENT),
        }
    }

    fn open(&self, _req: &Request, ino: INodeNo, flags: OpenFlags, reply: ReplyOpen) {
        let state = self.shared.state.lock();
        match state.tree.nodes.get(&ino.0).map(|n| &n.kind) {
            None => reply.error(Errno::ENOENT),
            Some(NodeKind::Dir { .. }) => reply.error(Errno::EISDIR),
            Some(NodeKind::File(_)) if flags.acc_mode() != OpenAccMode::O_RDONLY => {
                reply.error(Errno::EROFS);
            }
            // A copy's contents never change, so cached pages stay valid.
            Some(NodeKind::File(_)) => reply.opened(FileHandle(0), FopenFlags::FOPEN_KEEP_CACHE),
        }
    }

    fn read(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        size: u32,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyData,
    ) {
        self.shared.read(ino.0, offset, size, Box::new(reply));
    }

    fn readdir(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let state = self.shared.state.lock();
        let Some(node) = state.tree.nodes.get(&ino.0) else {
            return reply.error(Errno::ENOENT);
        };
        let NodeKind::Dir { children, .. } = &node.kind else {
            return reply.error(Errno::ENOTDIR);
        };
        let dots = [
            (ino.0, FileType::Directory, OsStr::new(".")),
            (node.parent, FileType::Directory, OsStr::new("..")),
        ];
        let entries = dots.into_iter().chain(children.iter().map(|c| {
            let child = &state.tree.nodes[c];
            (*c, file_type(child.is_dir()), child.name.as_os_str())
        }));
        for (i, (ino, kind, name)) in entries.enumerate().skip(offset as usize) {
            if reply.add(INodeNo(ino), i as u64 + 1, kind, name) {
                break;
            }
        }
        reply.ok();
    }

    fn access(&self, _req: &Request, ino: INodeNo, mask: AccessFlags, reply: ReplyEmpty) {
        let exists = self.shared.state.lock().tree.nodes.contains_key(&ino.0);
        if !exists {
            reply.error(Errno::ENOENT);
        } else if mask.contains(AccessFlags::W_OK) {
            reply.error(Errno::EROFS);
        } else {
            reply.ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use ironrdp_cliprdr::backend::ClipboardMessage;
    use ironrdp_cliprdr::pdu::{FileContentsFlags, FileContentsResponse};

    use super::super::RemoteFiles;
    use super::super::tests::{dir, file, named};
    use crate::session::SessionCmd;

    /// Mounts the filesystem and reads a file through it, answering the requests the way a
    /// server would (including a short answer). Skipped where FUSE isn't available.
    #[test]
    fn reads_go_to_the_server() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let remote = Arc::new(RemoteFiles::new(tx));
        let conn = remote.connect();
        remote.clipboard_changed();

        let contents: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        // One size is missing, so it's asked for first.
        let files = [
            dir("dir"),
            named("dir\\data.bin"), // no size
            file("dir\\unread.bin", 5),
        ];
        assert!(remote.stage(&files, Some(9)).is_none());
        let Some(SessionCmd::Clipboard(ClipboardMessage::SendFileContentsRequest(size))) =
            rx.try_recv().ok()
        else {
            panic!("expected a size request");
        };
        assert_eq!(
            (size.index, size.flags, size.data_id),
            (1, FileContentsFlags::SIZE, Some(9))
        );
        let listing = remote
            .on_response(&FileContentsResponse::new_size_response(
                size.stream_id,
                contents.len() as u64,
            ))
            .expect("all sizes known");

        let paths = match remote.publish(&listing) {
            Ok(paths) => paths.unwrap(),
            Err(e) => {
                eprintln!("skipping: can't mount FUSE here ({e})");
                return;
            }
        };
        assert_eq!(paths.len(), 1);
        assert!(remote.owns(&paths[0]));
        let file = paths[0].join("data.bin");
        assert_eq!(
            std::fs::metadata(&file).unwrap().len(),
            contents.len() as u64
        );
        assert!(std::fs::OpenOptions::new().write(true).open(&file).is_err());

        let reader = std::thread::spawn({
            let file = file.clone();
            move || std::fs::read(file)
        });
        let mut served = 0;
        let mut short = true;
        while !reader.is_finished() {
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
                // Servers may send less than asked.
                end = start + 10;
                short = false;
            }
            served += end - start;
            let data = contents[start..end].to_vec();
            assert!(
                remote
                    .on_response(&FileContentsResponse::new_data_response(
                        req.stream_id,
                        data
                    ))
                    .is_none()
            );
        }
        assert_eq!(reader.join().unwrap().unwrap(), contents);
        assert!(served >= contents.len());

        // Once the connection is gone, reads fail instead of hanging.
        remote.disconnect(conn);
        assert!(std::fs::read(paths[0].join("unread.bin")).is_err());
        assert!(rx.try_recv().is_err());

        // Dropping it unmounts.
        let mount = paths[0].parent().unwrap().parent().unwrap().to_path_buf();
        drop(remote);
        assert!(!mount.exists());
    }
}
