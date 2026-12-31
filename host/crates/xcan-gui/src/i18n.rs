//! Static English and Chinese catalogs and pure locale selection.

use clap::ValueEnum;
use xcan_core::CanState;
use xcan_core::capture::CaptureFormat;
use xcan_core::session::SessionState;

use crate::model::{InputError, RecordingStatus, RestartStatus, ScanStatus, ThemeMode};
use crate::tx::{FrameKind, JobStatus, SingleTxStatus};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum LangArg {
    #[default]
    Auto,
    Zh,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

impl Lang {
    pub fn resolve(arg: LangArg) -> Self {
        match arg {
            LangArg::Zh => Self::Zh,
            LangArg::En => Self::En,
            LangArg::Auto => Self::detect_from_sources(
                std::env::var("LC_ALL").ok().as_deref(),
                std::env::var("LC_MESSAGES").ok().as_deref(),
                std::env::var("LANG").ok().as_deref(),
                system_locale().as_deref(),
            ),
        }
    }

    pub fn detect_from_sources(
        lc_all: Option<&str>,
        lc_messages: Option<&str>,
        lang: Option<&str>,
        os: Option<&str>,
    ) -> Self {
        let locale = [lc_all, lc_messages, lang, os]
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|value| !value.is_empty())
            .unwrap_or_default();
        let language = locale
            .split(['-', '_', '.', '@'])
            .next()
            .unwrap_or_default();
        if language.eq_ignore_ascii_case("zh") {
            Self::Zh
        } else {
            Self::En
        }
    }

    pub const fn text(self) -> &'static Text {
        match self {
            Self::Zh => &ZH,
            Self::En => &EN,
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn system_locale() -> Option<String> {
    sys_locale::get_locale()
}

#[cfg(not(any(windows, target_os = "macos")))]
const fn system_locale() -> Option<String> {
    None
}

impl Text {
    pub const fn scan_status(&self, status: &ScanStatus) -> &'static str {
        match status {
            ScanStatus::Idle => self.idle,
            ScanStatus::Scanning => self.scanning,
            ScanStatus::Ready => self.ready,
            ScanStatus::Error(_) => self.scan_failed,
        }
    }

    pub const fn session_state(&self, state: SessionState) -> &'static str {
        match state {
            SessionState::Opening => self.opening,
            SessionState::Running => self.running,
            SessionState::BusOff => self.bus_off,
            SessionState::Stopped => self.stopped,
            SessionState::Disconnected => self.disconnected,
            SessionState::Failed => self.failed,
            SessionState::Closed => self.closed,
        }
    }

    pub const fn can_state(&self, state: Option<CanState>) -> &'static str {
        match state {
            Some(CanState::ErrorActive) => self.error_active,
            Some(CanState::ErrorWarning) => self.error_warning,
            Some(CanState::ErrorPassive) => self.error_passive,
            Some(CanState::BusOff) => self.bus_off,
            Some(CanState::Stopped) => self.stopped,
            None => self.unavailable,
        }
    }

    pub const fn frame_kind(&self, kind: FrameKind) -> &'static str {
        match kind {
            FrameKind::Classic => self.classic_data,
            FrameKind::Rtr => self.rtr,
            FrameKind::Fd => self.can_fd,
            FrameKind::FdBrs => self.can_fd_brs,
        }
    }

    pub const fn theme(&self, theme: ThemeMode) -> &'static str {
        match theme {
            ThemeMode::Light => self.light,
            ThemeMode::Dark => self.dark,
        }
    }

    pub const fn format(&self, format: CaptureFormat) -> &'static str {
        match format {
            CaptureFormat::Csv => self.csv,
            CaptureFormat::Jsonl => self.jsonl,
            CaptureFormat::Candump => self.candump,
        }
    }

    pub const fn single_status(&self, status: &SingleTxStatus) -> &'static str {
        match status {
            SingleTxStatus::Idle => self.idle,
            SingleTxStatus::Pending => self.pending,
            SingleTxStatus::Confirmed => self.confirmed,
            SingleTxStatus::Error(_) => self.send_failed,
        }
    }

    pub const fn job_status(&self, status: &JobStatus) -> &'static str {
        match status {
            JobStatus::Stopped => self.stopped,
            JobStatus::Running => self.running,
            JobStatus::Updating => self.updating,
            JobStatus::Stopping => self.stopping,
            JobStatus::Completed => self.completed,
            JobStatus::Error(_) => self.job_failed,
        }
    }

    pub const fn restart_status(&self, status: &RestartStatus) -> &'static str {
        match status {
            RestartStatus::Idle => self.idle,
            RestartStatus::Pending => self.restarting,
            RestartStatus::Restarted => self.restarted,
            RestartStatus::Error(_) => self.restart_failed,
        }
    }

    pub const fn recording_status(&self, status: &RecordingStatus) -> &'static str {
        match status {
            RecordingStatus::Idle => self.idle,
            RecordingStatus::ConfirmOverwrite(_) => self.confirm_overwrite,
            RecordingStatus::Starting => self.starting,
            RecordingStatus::Active => self.recording,
            RecordingStatus::Flushing => self.flushing,
            RecordingStatus::Finished => self.finished,
            RecordingStatus::Error(_) => self.recording_failed,
        }
    }

    pub const fn input_error(&self, error: &InputError) -> &'static str {
        match error {
            InputError::NoSource => self.select_source,
            InputError::SourceUnavailable => self.source_unavailable,
            InputError::NominalBitrate => self.invalid_nominal_bitrate,
            InputError::DataBitrate => self.invalid_data_bitrate,
            InputError::SamplePoint => self.invalid_sample_point,
            InputError::DataSamplePoint => self.invalid_data_sample_point,
            InputError::Id => self.invalid_id,
            InputError::Mask => self.invalid_mask,
            InputError::MaskWithoutId => self.mask_without_id,
            InputError::Payload => self.invalid_payload,
            InputError::RtrPayload => self.rtr_payload,
            InputError::Dlc => self.invalid_dlc,
            InputError::Period => self.invalid_period,
            InputError::Count => self.invalid_count,
            InputError::JobMissing => self.job_missing,
            InputError::CountWhileRunning => self.count_while_running,
            InputError::StartConfirmation => self.confirm_periodic,
            InputError::RecordingPath => self.invalid_path,
            InputError::OverwriteConfirmation => self.confirm_overwrite,
            InputError::NoSession => self.no_session,
            InputError::NotRunning => self.not_running,
            InputError::ListenOnly => self.listen_only_send,
            InputError::FdDisabled => self.fd_disabled,
            InputError::RestartUnavailable => self.restart_unavailable,
            InputError::Busy => self.busy,
            InputError::Core(_) => self.operation_failed,
        }
    }
}

macro_rules! catalogs {
    ($($name:ident: $en:literal, $zh:literal;)*) => {
        pub struct Text { $(pub $name: &'static str,)* }
        const EN: Text = Text { $($name: $en,)* };
        const ZH: Text = Text { $($name: $zh,)* };
    };
}

catalogs! {
    title: "X-CAN Analyzer", "X-CAN 分析仪";
    setup: "Channel setup", "通道设置";
    source: "Source", "来源";
    serial: "Serial number", "序列号";
    scan: "Scan sources", "扫描来源";
    scanning: "Scanning sources…", "正在扫描来源…";
    scan_failed: "Source scan failed", "来源扫描失败";
    no_sources: "No sources available", "没有可用来源";
    select_source: "Select a CAN source", "请选择 CAN 来源";
    source_unavailable: "The selected source is unavailable", "所选来源不可用";
    open: "Open channel", "打开通道";
    close: "Close channel", "关闭通道";
    opening: "Opening channel…", "正在打开通道…";
    closing: "Closing channel…", "正在关闭通道…";
    closed: "Closed", "已关闭";
    nominal_bitrate: "Nominal bitrate", "仲裁段波特率";
    data_bitrate: "Data bitrate", "数据段波特率";
    sample_point: "Nominal sample point", "仲裁段采样点";
    data_sample_point: "Data sample point", "数据段采样点";
    use_nominal: "Use nominal sample point", "沿用仲裁段采样点";
    listen_only: "Listen only", "只听模式";
    termination: "Termination", "终端电阻";
    unchanged: "Keep device setting", "沿用设备设置";
    on: "On", "开启";
    off: "Off", "关闭";
    invalid_nominal_bitrate: "Choose a supported nominal bitrate", "请选择支持的仲裁段波特率";
    invalid_data_bitrate: "Choose a data bitrate supported by this adapter", "请选择适配器支持的数据段波特率";
    invalid_sample_point: "Choose a supported nominal sample point", "请选择支持的仲裁段采样点";
    invalid_data_sample_point: "Choose a valid CAN FD data sample point", "请选择有效的 CAN FD 数据段采样点";
    socketcan_channel_settings: "SocketCAN uses system channel settings", "SocketCAN 使用系统通道设置";
    socketcan_tx_notice: "SocketCAN transmit confirmations come from the kernel driver and provide weaker assurance than direct USB confirmations.", "SocketCAN 发送确认来自内核驱动，确认强度低于直接 USB 发送确认。";
    light: "Light", "浅色";
    dark: "Dark", "深色";
    theme: "Theme", "主题";
    language: "Language", "语言";
    english: "English", "English";
    chinese: "简体中文", "简体中文";
    live: "Live frames", "实时帧";
    per_id: "Per-ID", "按 ID 统计";
    empty_frames: "No frames to display", "没有可显示的帧";
    pause: "Pause display", "暂停显示";
    resume: "Resume display", "恢复显示";
    paused: "Display paused", "显示已暂停";
    follow: "Follow latest frame", "跟随最新帧";
    clear: "Clear display", "清除显示";
    filter: "Display filter", "显示过滤";
    filter_notice: "Recording includes all frames regardless of the display filter.", "录制包含所有帧，显示过滤不影响录制。";
    id: "ID", "ID";
    id_hex: "ID (hex)", "ID（十六进制）";
    mask_hex: "Mask (hex)", "掩码（十六进制）";
    id_type: "ID type", "ID 类型";
    any: "Any", "不限";
    standard: "Standard", "标准帧";
    extended: "Extended", "扩展帧";
    invalid_id: "Enter a valid hexadecimal ID for the selected ID type", "请输入符合所选 ID 类型的十六进制 ID";
    invalid_mask: "Enter a valid hexadecimal mask", "请输入有效的十六进制掩码";
    mask_without_id: "Enter an ID to use a mask", "使用掩码前请输入 ID";
    apply: "Apply", "应用";
    reset: "Reset", "重置";
    timestamp: "Timestamp", "时间戳";
    direction: "Direction", "方向";
    flags: "Flags", "标志";
    dlc: "DLC", "DLC";
    data: "Data", "数据";
    period: "Period", "周期";
    period_ms: "Period (ms)", "周期（ms）";
    count: "Count", "计数";
    seen_count: "Frames seen", "已观测帧数";
    changed_bytes: "Changed bytes", "变化字节";
    rx: "RX", "RX";
    tx: "TX", "TX";
    error_frames: "Error frames", "错误帧";
    io_errors: "I/O errors", "I/O 错误";
    tx_failures: "TX failures", "TX 失败";
    tx_missed_periods: "Missed TX periods", "错过的 TX 周期";
    device_overflows: "Device overflows", "设备溢出";
    backend_drops: "Backend drops", "后端丢帧";
    frame_drops: "Session frame drops", "会话丢帧";
    display_evictions: "Display evictions", "显示队列淘汰帧数";
    recording_drops: "Recording drops", "录制丢帧";
    jcan_tx_dropped: "JCAN TX drops", "JCAN TX 丢帧";
    event_drops: "Event drops", "丢失事件";
    untracked_ids_frames: "Frames without Per-ID tracking", "未按 ID 跟踪的帧";
    bus_status: "Bus status", "总线状态";
    bus_load: "Bus load", "总线负载";
    device_rx_drops: "Device RX drops", "设备 RX 丢帧";
    tec: "TEC", "TEC";
    rec: "REC", "REC";
    bus_off: "Bus-Off", "Bus-Off";
    error_active: "Error active", "错误主动";
    error_warning: "Error warning", "错误警告";
    error_passive: "Error passive", "错误被动";
    unavailable: "Unavailable", "不可用";
    disconnected: "Disconnected", "已断开";
    failed: "Failed", "失败";
    stopped: "Stopped", "已停止";
    running: "Running", "运行中";
    idle: "Idle", "空闲";
    ready: "Ready", "就绪";
    status: "Status", "状态";
    restart: "Restart bus", "重启总线";
    confirm_restart: "Restart the bus and cancel active periodic transmissions?", "重启总线并取消正在运行的周期发送？";
    restarting: "Restarting bus…", "正在重启总线…";
    restarted: "Bus restarted", "总线已重启";
    restart_failed: "Bus restart failed", "总线重启失败";
    restart_unavailable: "Restart is available when the channel is Bus-Off or stopped", "通道处于 Bus-Off 或停止时可以重启";
    single_tx: "Single transmit", "单次发送";
    frame_kind_label: "Frame type", "帧类型";
    classic_data: "Classic CAN data", "经典 CAN 数据帧";
    rtr: "RTR", "RTR";
    can_fd: "CAN FD", "CAN FD";
    can_fd_brs: "CAN FD + BRS", "CAN FD + BRS";
    brs: "BRS", "BRS";
    esi: "ESI", "ESI";
    payload: "Payload (hex)", "载荷（十六进制）";
    send: "Send", "发送";
    pending: "Pending", "等待确认";
    confirmed: "Confirmed", "已确认";
    send_failed: "Transmission failed", "发送失败";
    invalid_payload: "Enter hexadecimal bytes with a valid payload length", "请输入长度有效的十六进制字节";
    rtr_payload: "An RTR frame cannot contain payload bytes", "RTR 帧不能包含载荷字节";
    invalid_dlc: "DLC does not match the frame type or payload", "DLC 与帧类型或载荷不匹配";
    no_session: "Open a CAN channel first", "请先打开 CAN 通道";
    not_running: "The channel is not running", "通道未运行";
    listen_only_send: "Transmission is unavailable in listen-only mode", "只听模式下无法发送";
    fd_disabled: "Enable a CAN FD data bitrate before sending CAN FD frames", "发送 CAN FD 帧前请启用 CAN FD 数据段波特率";
    periodic_tx: "Periodic transmit", "周期发送";
    confirm_periodic: "Start periodic transmission on the bus?", "在总线上启动周期发送？";
    add_job: "Add job", "添加任务";
    edit_job: "Edit job", "编辑任务";
    delete_job: "Delete job", "删除任务";
    start_job: "Start job", "启动任务";
    stop_job: "Stop job", "停止任务";
    job_missing: "The periodic job no longer exists", "周期任务已不存在";
    invalid_period: "Enter a positive period within the supported range", "请输入支持范围内的正周期";
    invalid_count: "Enter a positive count or leave it empty for unlimited", "请输入正数，留空表示不限次数";
    unlimited: "Unlimited", "不限次数";
    count_while_running: "Stop the job before changing its count", "请先停止任务，再更改发送次数";
    confirmed_count: "Confirmed frames", "已确认帧数";
    updating: "Updating…", "正在更新…";
    stopping: "Stopping…", "正在停止…";
    completed: "Completed", "已完成";
    job_failed: "Periodic transmission failed", "周期发送失败";
    recording: "Recording", "录制中";
    recording_title: "Capture recording", "抓包录制";
    recording_path: "File path", "文件路径";
    recording_format: "Format", "格式";
    start_recording: "Start recording", "开始录制";
    stop_recording: "Stop recording", "停止录制";
    confirm_overwrite: "The recording file exists. Overwrite it?", "录制文件已存在。要覆盖吗？";
    overwrite: "Overwrite", "覆盖";
    starting: "Starting…", "正在启动…";
    flushing: "Flushing recording…", "正在写完录制文件…";
    finished: "Finished", "已完成";
    flushed_frames: "Frames written", "已写入帧数";
    invalid_path: "Enter a recording file path", "请输入录制文件路径";
    recording_failed: "Recording failed", "录制失败";
    csv: "CSV", "CSV";
    jsonl: "JSONL", "JSONL";
    candump: "candump", "candump";
    confirm: "Confirm", "确认";
    cancel: "Cancel", "取消";
    busy: "Wait for the current operation to finish", "请等待当前操作完成";
    operation_failed: "Operation failed", "操作失败";
    shutdown_timeout: "The channel or recording did not finish before the shutdown deadline", "关闭超时，通道或录制未能及时结束";
}
