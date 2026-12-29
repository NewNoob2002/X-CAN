use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread;

use super::{RecordingConfig, Reply};
use crate::XcanError;
use crate::capture::CapturedFrame;

pub(super) struct Recorder {
    input: Option<SyncSender<CapturedFrame>>,
    done: Arc<AtomicBool>,
}

impl Recorder {
    pub(super) fn start(
        config: RecordingConfig,
        interface: String,
        capacity: usize,
        started: &Reply<()>,
        finished: &Reply<u64>,
    ) -> Option<Self> {
        let (input, frames) = mpsc::sync_channel(capacity);
        let start_reply = started.clone();
        let finish_reply = finished.clone();
        let done = Arc::new(AtomicBool::new(false));
        let writer_done = Arc::clone(&done);
        let spawn = thread::Builder::new()
            .name("xcan-recorder".into())
            .spawn(move || {
                let result = record_file(&config, &interface, &frames, &start_reply);
                writer_done.store(true, Ordering::Release);
                let _ = finish_reply.send(result.map_err(XcanError::Recording));
            });
        match spawn {
            Ok(_) => Some(Self {
                input: Some(input),
                done,
            }),
            Err(error) => {
                let _ = started.send(Err(XcanError::Recording(copy_error(&error))));
                let _ = finished.send(Err(XcanError::Recording(error)));
                None
            }
        }
    }

    /// Returns true for a frame lost to the bounded queue.
    pub(super) fn offer(&mut self, frame: &CapturedFrame) -> bool {
        let Some(input) = &self.input else {
            return false;
        };
        match input.try_send(frame.clone()) {
            Ok(()) => false,
            Err(TrySendError::Full(_)) => true,
            Err(TrySendError::Disconnected(_)) => {
                self.stop();
                false
            }
        }
    }

    pub(super) fn stop(&mut self) {
        self.input = None;
    }

    pub(super) fn is_finished(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }
}

fn record_file(
    config: &RecordingConfig,
    interface: &str,
    frames: &Receiver<CapturedFrame>,
    started: &Reply<()>,
) -> io::Result<u64> {
    let ready = (|| {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .create_new(!config.overwrite)
            .truncate(config.overwrite)
            .open(&config.path)?;
        let mut out = BufWriter::with_capacity(64 * 1024, file);
        config.format.write_header(&mut out)?;
        out.flush()?;
        Ok(out)
    })();
    let mut out = match ready {
        Ok(out) => {
            let _ = started.send(Ok(()));
            out
        }
        Err(error) => {
            let _ = started.send(Err(XcanError::Recording(copy_error(&error))));
            return Err(error);
        }
    };
    let mut written = 0u64;
    for frame in frames {
        config.format.write_frame(&mut out, interface, &frame)?;
        written = written.saturating_add(1);
    }
    out.flush()?;
    Ok(written)
}

fn copy_error(error: &io::Error) -> io::Error {
    error.raw_os_error().map_or_else(
        || io::Error::new(error.kind(), error.to_string()),
        io::Error::from_raw_os_error,
    )
}
