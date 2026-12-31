//! Transmit editor, validated periodic definitions and job status.

use std::time::Duration;

use xcan_core::capture::parse_transmit_frame;
use xcan_core::protocol::gs_usb::len_to_dlc;
use xcan_core::{CanFrame, XcanError};

use crate::model::{InputError, parse_hex};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FrameKind {
    #[default]
    Classic,
    Rtr,
    Fd,
    FdBrs,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TxDraft {
    pub id: String,
    pub extended: bool,
    pub kind: FrameKind,
    /// Optional for data frames. For RTR it is the requested length (0–8).
    pub dlc: Option<u8>,
    pub payload: String,
}

impl TxDraft {
    pub fn validate(&self) -> Result<CanFrame, InputError> {
        let id = parse_hex(&self.id).ok_or(InputError::Id)?;
        if id > (if self.extended { 0x1fff_ffff } else { 0x7ff }) {
            return Err(InputError::Id);
        }
        let id = if self.extended {
            format!("{id:08X}")
        } else {
            format!("{id:03X}")
        };
        let payload = self.payload.trim();
        if self.kind != FrameKind::Rtr
            && !payload
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || byte == b'.')
        {
            return Err(InputError::Payload);
        }
        let frame = match self.kind {
            FrameKind::Classic => format!("{id}#{payload}"),
            FrameKind::Rtr => {
                let dlc = self.dlc.unwrap_or(0);
                if dlc > 8 {
                    return Err(InputError::Dlc);
                }
                if !payload.is_empty() {
                    return Err(InputError::RtrPayload);
                }
                format!("{id}#R{dlc}")
            }
            FrameKind::Fd => format!("{id}##0{payload}"),
            FrameKind::FdBrs => format!("{id}##1{payload}"),
        };
        // The public core parser uses the same validator as Session::send.
        let frame = parse_transmit_frame(&frame).map_err(|_| InputError::Payload)?;
        let dlc = len_to_dlc(frame.data.len(), frame.fd).map_err(|_| InputError::Dlc)?;
        if self.dlc.is_some_and(|expected| expected != dlc) {
            return Err(InputError::Dlc);
        }
        Ok(frame)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodicDraft {
    pub frame: TxDraft,
    pub period_ms: u64,
    pub count: Option<u64>,
}

impl Default for PeriodicDraft {
    fn default() -> Self {
        Self {
            frame: TxDraft::default(),
            period_ms: 100,
            count: None,
        }
    }
}

impl PeriodicDraft {
    pub fn validate(&self) -> Result<CanFrame, InputError> {
        if self.period_ms == 0 || self.period().as_secs() > u64::from(u32::MAX) {
            return Err(InputError::Period);
        }
        if self.count == Some(0) {
            return Err(InputError::Count);
        }
        self.frame.validate()
    }

    pub const fn period(&self) -> Duration {
        Duration::from_millis(self.period_ms)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct JobSlot(u64);

#[derive(Debug)]
pub enum JobStatus {
    Stopped,
    Running,
    Updating,
    Stopping,
    Completed,
    Error(XcanError),
}

impl JobStatus {
    pub const fn is_active(&self) -> bool {
        matches!(self, Self::Running | Self::Updating | Self::Stopping)
    }
}

#[derive(Debug)]
pub struct PeriodicEntry {
    pub slot: JobSlot,
    pub draft: PeriodicDraft,
    pub confirmed: u64,
    pub status: JobStatus,
}

#[derive(Debug, Default)]
pub enum SingleTxStatus {
    #[default]
    Idle,
    Pending,
    Confirmed,
    Error(XcanError),
}

#[derive(Debug, Default)]
pub struct TxState {
    pub single_draft: TxDraft,
    pub single: SingleTxStatus,
    jobs: Vec<PeriodicEntry>,
    next_slot: u64,
    confirmation: Option<JobSlot>,
}

impl TxState {
    pub fn jobs(&self) -> &[PeriodicEntry] {
        &self.jobs
    }

    pub fn job(&self, slot: JobSlot) -> Option<&PeriodicEntry> {
        self.jobs.iter().find(|job| job.slot == slot)
    }

    pub(crate) fn job_mut(&mut self, slot: JobSlot) -> Option<&mut PeriodicEntry> {
        self.jobs.iter_mut().find(|job| job.slot == slot)
    }

    pub fn add_job(&mut self, draft: PeriodicDraft) -> Result<JobSlot, InputError> {
        draft.validate()?;
        let slot = JobSlot(self.next_slot);
        self.next_slot += 1;
        self.jobs.push(PeriodicEntry {
            slot,
            draft,
            confirmed: 0,
            status: JobStatus::Stopped,
        });
        Ok(slot)
    }

    pub const fn start_confirmation(&self) -> Option<JobSlot> {
        self.confirmation
    }

    pub fn request_start(&mut self, slot: JobSlot) -> Result<(), InputError> {
        let job = self.job(slot).ok_or(InputError::JobMissing)?;
        if job.status.is_active() {
            return Err(InputError::Busy);
        }
        self.confirmation = Some(slot);
        Ok(())
    }

    pub const fn cancel_start(&mut self) {
        self.confirmation = None;
    }

    pub(crate) fn invalidate_confirmation(&mut self, slot: JobSlot) {
        if self.confirmation == Some(slot) {
            self.cancel_start();
        }
    }

    pub(crate) fn remove_job(&mut self, slot: JobSlot) {
        self.invalidate_confirmation(slot);
        self.jobs.retain(|job| job.slot != slot);
    }

    pub(crate) fn clear_running(&mut self) {
        self.cancel_start();
        for job in &mut self.jobs {
            if job.status.is_active() {
                job.status = JobStatus::Stopped;
            }
        }
    }
}
