use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

pub struct DockOpenFiles {
    receiver: Receiver<PathBuf>,
    #[cfg(target_os = "macos")]
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    #[cfg(target_os = "macos")]
    queue_path: Option<PathBuf>,
}

impl DockOpenFiles {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::channel();

        #[cfg(target_os = "macos")]
        let (stop, queue_path) = start_queue_reader(sender);

        #[cfg(not(target_os = "macos"))]
        drop(sender);

        Self {
            receiver,
            #[cfg(target_os = "macos")]
            stop,
            #[cfg(target_os = "macos")]
            queue_path,
        }
    }

    pub fn try_recv(&self) -> Option<PathBuf> {
        self.receiver.try_recv().ok()
    }
}

#[cfg(target_os = "macos")]
fn start_queue_reader(
    sender: mpsc::Sender<PathBuf>,
) -> (
    Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    Option<PathBuf>,
) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::Duration;

    let Some(queue_path) = std::env::var_os("COMIC_VIEWER_OPEN_QUEUE").map(PathBuf::from) else {
        return (None, None);
    };
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let thread_path = queue_path.clone();
    let spawned = thread::Builder::new()
        .name("dock-open-files".to_owned())
        .spawn(move || {
            let mut offset = 0_u64;
            let mut buffered = Vec::new();
            while !thread_stop.load(Ordering::Relaxed) {
                if let Ok(mut file) = std::fs::File::open(&thread_path) {
                    use std::io::{Read, Seek, SeekFrom};
                    if let Ok(length) = file.metadata().map(|metadata| metadata.len()) {
                        if length < offset {
                            offset = 0;
                            buffered.clear();
                        }
                        if file.seek(SeekFrom::Start(offset)).is_ok() {
                            let mut bytes = Vec::new();
                            if let Ok(read) = file.read_to_end(&mut bytes) {
                                offset += read as u64;
                                buffered.extend_from_slice(&bytes);
                            }
                        }
                    }
                }

                for path in parse_records(&mut buffered) {
                    if sender.send(PathBuf::from(path)).is_err() {
                        return;
                    }
                }
                thread::sleep(Duration::from_millis(100));
            }
        });

    if spawned.is_ok() {
        (Some(stop), Some(queue_path))
    } else {
        (None, None)
    }
}

#[cfg(target_os = "macos")]
fn parse_records(buffered: &mut Vec<u8>) -> Vec<String> {
    let mut paths = Vec::new();
    while buffered.len() >= 4 {
        let length =
            u32::from_be_bytes([buffered[0], buffered[1], buffered[2], buffered[3]]) as usize;
        if length == 0 || length > 1024 * 1024 {
            buffered.clear();
            break;
        }
        if buffered.len() < 4 + length {
            break;
        }
        paths.push(String::from_utf8_lossy(&buffered[4..4 + length]).into_owned());
        buffered.drain(..4 + length);
    }
    paths
}

#[cfg(target_os = "macos")]
impl Drop for DockOpenFiles {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;

        if let Some(stop) = &self.stop {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(path) = &self.queue_path {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_records;

    #[test]
    fn parses_complete_records_and_keeps_partial_tail() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&3_u32.to_be_bytes());
        bytes.extend_from_slice(b"one");
        bytes.extend_from_slice(&5_u32.to_be_bytes());
        bytes.extend_from_slice(b"two");

        assert_eq!(parse_records(&mut bytes), ["one"]);
        assert_eq!(bytes.len(), 7);

        bytes.extend_from_slice(b"!!");
        assert_eq!(parse_records(&mut bytes), ["two!!"]);
        assert!(bytes.is_empty());
    }
}
