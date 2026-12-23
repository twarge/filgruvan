//! Says when to look. What has happened is never taken from here: the kernel
//! drops messages when there are too many.

use std::{
    os::fd::OwnedFd,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::Notify;

pub struct Watch {
    #[cfg(target_os = "linux")]
    kernel: OwnedFd,
    #[cfg(target_os = "linux")]
    reading: tokio::task::JoinHandle<()>,
    /// There are more folders than the kernel watches for one person.
    is_full: AtomicBool,
}

#[cfg(target_os = "linux")]
impl Watch {
    /// Tells `news` of everything, for as long as this is kept.
    pub fn start(news: Arc<Notify>) -> std::io::Result<Arc<Self>> {
        use rustix::fs::inotify::{self, CreateFlags};
        use tokio::io::{Interest, unix::AsyncFd};
        let kernel = inotify::init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC)?;
        // SAFETY: the handle is its own, always names the same open file, and is
        // closed only when it is dropped.
        let ready = unsafe { AsyncFd::register_with_interest(kernel.try_clone()?, Interest::READABLE) }?;
        let reading = tokio::spawn(async move {
            let mut buffer = vec![0; 64 << 10];
            while let Ok(mut guard) = ready.readable().await {
                match guard.try_io(|fd| Ok(rustix::io::read(fd.get_ref(), &mut buffer)?)) {
                    Ok(Ok(_)) => news.notify_one(),
                    Ok(Err(e)) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Ok(Err(e)) => {
                        // The regular look finds everything all the same.
                        tracing::warn!("changes can’t be watched any more: {e}");
                        return;
                    }
                    Err(_) => {}
                }
            }
        });
        Ok(Arc::new(Self { kernel, reading, is_full: AtomicBool::new(false) }))
    }

    /// Watches what happens in a folder. Doing so twice is fine.
    pub fn add(&self, folder: &OwnedFd) {
        use rustix::{fs::inotify::{self, WatchFlags}, io::Errno};
        use std::os::fd::AsRawFd;
        let what = WatchFlags::MODIFY
            | WatchFlags::ATTRIB
            | WatchFlags::CLOSE_WRITE
            | WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::MOVED_FROM
            | WatchFlags::MOVED_TO
            | WatchFlags::ONLYDIR
            | WatchFlags::EXCL_UNLINK;
        // By way of the open folder, as its path may lead elsewhere by now.
        let path = format!("/proc/self/fd/{}", folder.as_raw_fd());
        let is_full = match inotify::add_watch(&self.kernel, path, what) {
            Err(Errno::NOSPC) => true,
            Err(e) => {
                tracing::debug!("a folder can’t be watched: {e}");
                return;
            }
            Ok(_) => return,
        };
        if is_full && !self.is_full.swap(true, Ordering::Relaxed) {
            tracing::warn!("there are more folders than the system watches for one person");
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for Watch {
    fn drop(&mut self) {
        self.reading.abort();
    }
}

#[cfg(not(target_os = "linux"))]
impl Watch {
    pub fn start(_: Arc<Notify>) -> std::io::Result<Arc<Self>> {
        Ok(Arc::new(Self { is_full: AtomicBool::new(true) }))
    }

    pub fn add(&self, _: &OwnedFd) {}
}

impl Watch {
    /// Whether some folder isn't watched, since this was asked last.
    pub fn was_full(&self) -> bool {
        self.is_full.swap(cfg!(not(target_os = "linux")), Ordering::Relaxed)
    }
}
