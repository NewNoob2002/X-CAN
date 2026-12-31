//! Pure, GPUI-independent UI form and interaction state for unit testing and view binding.

use xcan_core::capture::CaptureFormat;

use crate::format::{build_periodic_draft, build_tx_draft, sync_recording_extension};
use crate::model::{DisplayFilter, FilterIdType, InputError, LiveState};
use crate::tx::{FrameKind, JobSlot, PeriodicDraft, TxDraft};

/// Text-field state for the live/per-ID display filter bar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilterForm {
    pub id: String,
    pub mask: String,
    pub id_type: FilterIdType,
    pub error: Option<String>,
}

impl FilterForm {
    pub fn parse(&self) -> Result<DisplayFilter, InputError> {
        DisplayFilter::parse(&self.id, &self.mask, self.id_type)
    }

    pub fn reset(&mut self) {
        self.id.clear();
        self.mask.clear();
        self.id_type = FilterIdType::Any;
        self.error = None;
    }
}

/// Text-field state for the single-shot transmit composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleTxForm {
    pub id: String,
    pub extended: bool,
    pub kind: FrameKind,
    pub dlc: String,
    pub payload: String,
}

impl Default for SingleTxForm {
    fn default() -> Self {
        Self {
            id: "123".to_owned(),
            extended: false,
            kind: FrameKind::Classic,
            dlc: String::new(),
            payload: "01 02 03 04".to_owned(),
        }
    }
}

impl SingleTxForm {
    pub fn to_draft(&self) -> Result<TxDraft, InputError> {
        build_tx_draft(&self.id, self.extended, self.kind, &self.dlc, &self.payload)
    }

    pub fn validate(&self, live: Option<&LiveState>) -> Result<TxDraft, InputError> {
        let draft = self.to_draft()?;
        let frame = draft.validate()?;
        if let Some(live) = live {
            live.check_transmit(&frame)?;
        }
        Ok(draft)
    }
}

/// Text-field state for adding or editing a periodic transmit job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodicForm {
    pub editing: Option<JobSlot>,
    pub id: String,
    pub extended: bool,
    pub kind: FrameKind,
    pub dlc: String,
    pub payload: String,
    pub period_ms: String,
    pub count: String,
}

impl Default for PeriodicForm {
    fn default() -> Self {
        Self {
            editing: None,
            id: "200".to_owned(),
            extended: false,
            kind: FrameKind::Classic,
            dlc: String::new(),
            payload: "AA 55".to_owned(),
            period_ms: "100".to_owned(),
            count: String::new(),
        }
    }
}

impl PeriodicForm {
    pub fn load_from(&mut self, slot: JobSlot, draft: &PeriodicDraft) {
        self.editing = Some(slot);
        self.id.clone_from(&draft.frame.id);
        self.extended = draft.frame.extended;
        self.kind = draft.frame.kind;
        self.dlc = draft.frame.dlc.map_or_else(String::new, |d| d.to_string());
        self.payload = draft.frame.payload.replace('.', " ");
        self.period_ms = draft.period_ms.to_string();
        self.count = draft.count.map_or_else(String::new, |c| c.to_string());
    }

    pub fn cancel_edit(&mut self) {
        self.editing = None;
    }

    pub fn build(&self) -> Result<PeriodicDraft, InputError> {
        build_periodic_draft(
            &self.id,
            self.extended,
            self.kind,
            &self.dlc,
            &self.payload,
            &self.period_ms,
            &self.count,
        )
    }
}

/// Aggregated UI form & dialog flags decoupled from GPUI handles.
#[derive(Debug, Default)]
pub struct UiFormState {
    pub filter: FilterForm,
    pub single_tx: SingleTxForm,
    pub periodic: PeriodicForm,
    pub recording_dialog_open: bool,
    pub confirm_restart_open: bool,
    pub file_picker_error: bool,
}

impl UiFormState {
    pub fn apply_filter(&mut self, live: &mut LiveState) -> Result<(), InputError> {
        let parsed = self.filter.parse()?;
        live.display.set_filter(parsed);
        self.filter.error = None;
        Ok(())
    }

    pub fn reset_filter(&mut self, live: &mut LiveState) {
        self.filter.reset();
        live.display.set_filter(DisplayFilter::default());
    }

    pub fn set_recording_format(&mut self, live: &mut LiveState, format: CaptureFormat) {
        let current = live.recording.path.to_string_lossy().into_owned();
        let next = sync_recording_extension(&current, format);
        live.recording.format = format;
        live.recording.path = next.into();
        live.recording.cancel_overwrite();
    }
}
