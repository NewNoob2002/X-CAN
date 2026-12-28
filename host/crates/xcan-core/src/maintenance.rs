//! Device selection and maintenance operations across App and Boot modes.

use std::time::{Duration, Instant};

use crate::backend::nusb_usb::select_device;
use crate::protocol::boot::{BootClient, IDLE_TIMEOUT, validate_signed_image};
use crate::protocol::control::ControlClient;
use crate::{
    AppInfo, BootConfig, ControlTransport, DeviceDescriptor, DeviceDiscovery, DeviceMode, Result,
    XcanError,
};

pub const DEVICE_MODES: [DeviceMode; 2] = [DeviceMode::App, DeviceMode::Boot];
const ENUM_TIMEOUT: Duration = Duration::from_secs(10);
const ENUM_POLL: Duration = Duration::from_millis(50);

/// Open a device in either mode. The serial number is the USB chip UID.
pub fn open_selected(
    discovery: &dyn DeviceDiscovery,
    serial: Option<&str>,
) -> Result<Box<dyn ControlTransport>> {
    let device = select_device(&discovery.scan(&DEVICE_MODES)?, serial)?;
    discovery.open_control(&device.serial, device.mode)
}

/// Select an App device while distinguishing Boot mode from a missing device.
pub fn select_app(
    discovery: &dyn DeviceDiscovery,
    serial: Option<&str>,
) -> Result<DeviceDescriptor> {
    let mut devices = discovery.scan(&DEVICE_MODES)?;
    if serial.is_none() && devices.iter().any(|device| device.mode == DeviceMode::App) {
        devices.retain(|device| device.mode == DeviceMode::App);
    }
    let device = select_device(&devices, serial)?;
    if device.mode == DeviceMode::Boot {
        return Err(XcanError::Unsupported(format!(
            "X-CAN {} is in Boot mode; run `xcan-tui reboot` (or `flash` if the App image is invalid)",
            device.serial
        )));
    }
    Ok(device)
}

/// Switch modes, release the old interface, and open the same device in the new mode.
pub fn switch_mode(
    discovery: &dyn DeviceDiscovery,
    device: Box<dyn ControlTransport>,
    target: DeviceMode,
) -> Result<Box<dyn ControlTransport>> {
    let serial = device.serial().to_owned();
    if device.mode() == target {
        return Err(XcanError::InvalidArgument(format!(
            "{serial} is already in {} mode",
            target.as_str()
        )));
    }
    let switched = match target {
        DeviceMode::Boot => ControlClient::new(&*device).enter_boot(),
        DeviceMode::App => {
            let boot = BootClient::new(&*device);
            boot.wait_idle(IDLE_TIMEOUT, false)?;
            if !boot.get_info()?.app_valid {
                return Err(XcanError::InvalidArgument(
                    "App image is invalid; flash a signed image before rebooting".into(),
                ));
            }
            boot.reboot(false)
        }
    };
    // The device may reset before the USB transfer finishes. Verify on the new interface.
    match switched {
        Ok(()) | Err(XcanError::Disconnected { .. } | XcanError::Timeout { .. }) => {}
        Err(error) => return Err(error),
    }
    drop(device);
    open_after_switch(discovery, &serial, target)
}

fn open_after_switch(
    discovery: &dyn DeviceDiscovery,
    serial: &str,
    target: DeviceMode,
) -> Result<Box<dyn ControlTransport>> {
    let deadline = Instant::now() + ENUM_TIMEOUT;
    let mut last_open_error = None;
    loop {
        // USB enumeration can precede WinUSB binding or completion of Linux udev rules.
        match discovery.open_control(serial, target) {
            Ok(device)
                if device.mode() == target && device.serial().eq_ignore_ascii_case(serial) =>
            {
                return Ok(device);
            }
            Ok(_) => {
                return Err(XcanError::Protocol(format!(
                    "opened the wrong device while waiting for {serial} ({})",
                    target.as_str()
                )));
            }
            Err(XcanError::NotFound(_)) => {}
            Err(
                error @ (XcanError::Io(_)
                | XcanError::Permission { .. }
                | XcanError::Disconnected { .. }
                | XcanError::Timeout { .. }),
            ) => {
                last_open_error = Some(error);
            }
            Err(error) => return Err(error),
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let detail = last_open_error
                .map_or_else(String::new, |error| format!("; last open error: {error}"));
            let hint = if cfg!(windows) {
                "; check the WinUSB driver binding"
            } else {
                ""
            };
            return Err(XcanError::Timeout {
                operation: format!(
                    "waiting for {serial} to open in {} mode{detail}{hint}",
                    target.as_str()
                ),
            });
        }
        std::thread::sleep(ENUM_POLL.min(remaining));
    }
}

/// Result of flashing an image. The running version is available after reboot.
#[derive(Debug)]
pub struct FlashResult {
    pub serial: String,
    pub app: Option<AppInfo>,
}

/// Validate before USB discovery, then flash from either App or Boot.
pub fn flash(
    discovery: &dyn DeviceDiscovery,
    serial: Option<&str>,
    image: &[u8],
    no_reboot: bool,
    on_progress: &mut dyn FnMut(usize, usize),
) -> Result<FlashResult> {
    let crc32 = validate_signed_image(image)?;
    let device = open_selected(discovery, serial)?;
    let boot = if device.mode() == DeviceMode::Boot {
        device
    } else {
        switch_mode(discovery, device, DeviceMode::Boot)?
    };
    BootClient::new(&*boot).upload_validated_image(image, crc32, on_progress)?;

    let serial = boot.serial().to_owned();
    let app = if no_reboot {
        None
    } else {
        let app = switch_mode(discovery, boot, DeviceMode::App)?;
        Some(ControlClient::new(&*app).get_info()?)
    };
    Ok(FlashResult { serial, app })
}

/// A partial update to Boot product configuration. An empty string clears its field.
#[derive(Debug, Default)]
pub struct ConfigPatch {
    pub hw_revision: Option<u8>,
    pub serial: Option<String>,
    pub label: Option<String>,
}

impl ConfigPatch {
    /// Read the current record, update the supplied fields, and verify the write by readback.
    pub fn apply<T: ControlTransport + ?Sized>(
        self,
        boot: &BootClient<'_, T>,
    ) -> Result<BootConfig> {
        if self.hw_revision.is_none() && self.serial.is_none() && self.label.is_none() {
            return Err(XcanError::InvalidArgument(
                "specify at least one config field".into(),
            ));
        }
        boot.wait_idle(IDLE_TIMEOUT, false)?;
        let mut config = boot.read_config()?;
        if let Some(hw_revision) = self.hw_revision {
            config.hw_revision = hw_revision;
        }
        if let Some(serial) = self.serial {
            config.serial = serial;
        }
        if let Some(label) = self.label {
            config.label = label;
        }
        boot.write_config_verified(&config)?;
        Ok(config)
    }
}
