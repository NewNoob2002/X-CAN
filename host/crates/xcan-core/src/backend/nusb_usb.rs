//! Pure-Rust `nusb` transport backend for X-CAN control, boot, and user-space `gs_usb`.

use std::io;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use nusb::transfer::{
    Buffer, Bulk, Completion, ControlIn, ControlOut, ControlType, EndpointDirection, In, Out,
    Recipient, TransferError,
};
use nusb::{DeviceInfo, Endpoint, ErrorKind, Interface, MaybeFuture};

use crate::error::{Result, XcanError};
use crate::transport::{BulkTransport, ControlTransport, DeviceDiscovery, usb_ids};
use crate::types::{DeviceDescriptor, DeviceMode};

/// Select a single device, optionally by its case-insensitive chip UID.
pub fn select_device(
    devices: &[DeviceDescriptor],
    serial: Option<&str>,
) -> Result<DeviceDescriptor> {
    select(devices, serial, |device| device).cloned()
}

fn select<'a, T>(
    devices: &'a [T],
    serial: Option<&str>,
    descriptor: impl Fn(&T) -> &DeviceDescriptor,
) -> Result<&'a T> {
    if devices.is_empty() {
        return Err(XcanError::NotFound("no X-CAN App or Boot devices".into()));
    }

    let mut matches = devices.iter().filter(|device| {
        serial.is_none_or(|serial| descriptor(device).serial.eq_ignore_ascii_case(serial))
    });
    let first = matches.next();
    if let Some(device) = first {
        if matches.next().is_none() {
            return Ok(device);
        }
    }

    let available = devices
        .iter()
        .map(|device| {
            let device = descriptor(device);
            format!("{} ({})", device.serial, device.mode.as_str())
        })
        .collect::<Vec<_>>()
        .join(", ");
    match first {
        Some(_) => Err(XcanError::AmbiguousDevice(available)),
        None => Err(XcanError::NotFound(format!(
            "serial {}; available devices: {available}",
            serial.unwrap_or_default()
        ))),
    }
}

/// Wait for this chip UID to reappear in the target firmware mode.
/// Scan failures are retried until the deadline.
pub fn wait_for_reenumeration(
    discovery: &dyn DeviceDiscovery,
    serial: &str,
    target: DeviceMode,
    timeout: Duration,
    poll_interval: Duration,
) -> Result<DeviceDescriptor> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Ok(mut devices) = discovery.scan(&[target]) {
            devices.retain(|device| {
                device.mode == target && device.serial.eq_ignore_ascii_case(serial)
            });
            if !devices.is_empty() && start.elapsed() < timeout {
                return select_device(&devices, Some(serial));
            }
        }
        std::thread::sleep(poll_interval.min(timeout.saturating_sub(start.elapsed())));
    }
    Err(timeout_error(format!(
        "waiting for serial {serial} to enumerate as {}",
        target.as_str()
    )))
}

/// Discover and open X-CAN USB devices through `nusb`.
#[derive(Debug, Default, Clone, Copy)]
pub struct NusbDiscovery;

impl NusbDiscovery {
    fn enumerate(
        modes: &[DeviceMode],
    ) -> Result<impl Iterator<Item = (DeviceDescriptor, DeviceInfo)>> {
        let devices = nusb::list_devices()
            .wait()
            .map_err(|error| map_usb_error("enumerating X-CAN devices", error))?;
        Ok(devices.filter_map(|info| {
            let mode = match (info.vendor_id(), info.product_id()) {
                (usb_ids::VID, usb_ids::APP_PID) => DeviceMode::App,
                (usb_ids::VID, usb_ids::BOOT_PID) => DeviceMode::Boot,
                _ => return None,
            };
            if !modes.contains(&mode) {
                return None;
            }
            let serial = info.serial_number().filter(|serial| !serial.is_empty())?;
            let descriptor = DeviceDescriptor {
                serial: serial.to_owned(),
                mode,
                bus_id: info.bus_id().to_owned(),
                device_address: info.device_address(),
            };
            Some((descriptor, info))
        }))
    }

    fn open_interface(
        serial: &str,
        mode: DeviceMode,
        interface: u8,
        detach_kernel_driver: bool,
    ) -> Result<NusbControlTransport> {
        let devices = Self::enumerate(&[mode])?.collect::<Vec<_>>();
        let (descriptor, info) = select(&devices, Some(serial), |(descriptor, _)| descriptor)?;
        let device = info
            .open()
            .wait()
            .map_err(|error| map_usb_error("opening X-CAN device", error))?;
        // nusb only detaches a kernel driver on Linux; elsewhere both calls only claim.
        let claimed = if detach_kernel_driver {
            device.detach_and_claim_interface(interface).wait()
        } else {
            device.claim_interface(interface).wait()
        };
        Ok(NusbControlTransport {
            interface: claimed.map_err(|error| map_usb_error("claiming X-CAN interface", error))?,
            mode,
            serial: descriptor.serial.clone(),
        })
    }

    /// Claim App interface 0 and open its control and bulk endpoints for `gs_usb`.
    pub fn open_can_endpoints(
        &self,
        serial: &str,
        detach_kernel_driver: bool,
    ) -> Result<(NusbControlTransport, NusbBulkTransport)> {
        let control = Self::open_interface(
            serial,
            DeviceMode::App,
            usb_ids::INTERFACE_CAN,
            detach_kernel_driver,
        )?;
        let ep_in = control
            .interface
            .endpoint(usb_ids::EP_CAN_IN)
            .map_err(|error| map_usb_error("opening X-CAN bulk IN endpoint", error))?;
        let ep_out = control
            .interface
            .endpoint(usb_ids::EP_CAN_OUT)
            .map_err(|error| map_usb_error("opening X-CAN bulk OUT endpoint", error))?;
        let bulk = NusbBulkTransport {
            ep_in: Mutex::new(ep_in),
            ep_out: Mutex::new(ep_out),
        };
        Ok((control, bulk))
    }
}

impl DeviceDiscovery for NusbDiscovery {
    fn scan(&self, modes: &[DeviceMode]) -> Result<Vec<DeviceDescriptor>> {
        Ok(Self::enumerate(modes)?.map(|(device, _)| device).collect())
    }

    fn open_control(&self, serial: &str, mode: DeviceMode) -> Result<Box<dyn ControlTransport>> {
        let interface = match mode {
            DeviceMode::App => usb_ids::INTERFACE_CONTROL,
            DeviceMode::Boot => usb_ids::INTERFACE_BOOT,
        };
        Ok(Box::new(Self::open_interface(
            serial, mode, interface, false,
        )?))
    }
}

/// Vendor-interface control transfers on a claimed X-CAN interface.
pub struct NusbControlTransport {
    interface: Interface,
    mode: DeviceMode,
    serial: String,
}

impl NusbControlTransport {
    fn control_index(&self, interface: u8) -> Result<u16> {
        let claimed = self.interface.interface_number();
        if interface != claimed {
            return Err(XcanError::InvalidArgument(format!(
                "interface {interface} was requested, but interface {claimed} is claimed"
            )));
        }
        Ok(u16::from(interface))
    }
}

impl ControlTransport for NusbControlTransport {
    fn mode(&self) -> DeviceMode {
        self.mode
    }

    fn serial(&self) -> &str {
        &self.serial
    }

    fn control_in(
        &self,
        interface: u8,
        request: u8,
        value: u16,
        length: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>> {
        let transfer = ControlIn {
            control_type: ControlType::Vendor,
            recipient: Recipient::Interface,
            request,
            value,
            index: self.control_index(interface)?,
            length: u16::try_from(length).map_err(|_| invalid_length("control IN", length))?,
        };
        self.interface
            .control_in(transfer, timeout)
            .wait()
            .map_err(|error| map_transfer_error("control IN", error))
    }

    fn control_out(
        &self,
        interface: u8,
        request: u8,
        value: u16,
        data: &[u8],
        timeout: Duration,
    ) -> Result<()> {
        u16::try_from(data.len()).map_err(|_| invalid_length("control OUT", data.len()))?;
        let transfer = ControlOut {
            control_type: ControlType::Vendor,
            recipient: Recipient::Interface,
            request,
            value,
            index: self.control_index(interface)?,
            data,
        };
        self.interface
            .control_out(transfer, timeout)
            .wait()
            .map_err(|error| map_transfer_error("control OUT", error))
    }
}

/// Bulk transfers on the X-CAN `gs_usb` interface.
pub struct NusbBulkTransport {
    ep_in: Mutex<Endpoint<Bulk, In>>,
    ep_out: Mutex<Endpoint<Bulk, Out>>,
}

impl BulkTransport for NusbBulkTransport {
    fn bulk_in(&self, buf: &mut [u8], timeout: Duration) -> Result<usize> {
        const OPERATION: &str = "bulk IN";
        if buf.is_empty() {
            return Ok(0);
        }

        let mut endpoint = self
            .ep_in
            .lock()
            .map_err(|_| io::Error::other("bulk IN endpoint lock poisoned"))?;
        // nusb requires full USB packets even when the caller's buffer is smaller.
        let requested = buf
            .len()
            .checked_next_multiple_of(endpoint.max_packet_size())
            .filter(|&length| u32::try_from(length).is_ok())
            .ok_or_else(|| invalid_length(OPERATION, buf.len()))?;
        let completion = bulk_transfer(&mut endpoint, Buffer::new(requested), timeout, OPERATION)?;
        let payload = &completion.buffer[..];
        let destination = buf.get_mut(..payload.len()).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "bulk IN exceeded the receive buffer",
            )
        })?;
        destination.copy_from_slice(payload);
        Ok(destination.len())
    }

    fn bulk_out(&self, data: &[u8], timeout: Duration) -> Result<usize> {
        const OPERATION: &str = "bulk OUT";
        u32::try_from(data.len()).map_err(|_| invalid_length(OPERATION, data.len()))?;
        let mut endpoint = self
            .ep_out
            .lock()
            .map_err(|_| io::Error::other("bulk OUT endpoint lock poisoned"))?;
        let completion = bulk_transfer(&mut endpoint, Buffer::from(data), timeout, OPERATION)?;
        Ok(completion.actual_len)
    }
}

fn bulk_transfer<Dir: EndpointDirection>(
    endpoint: &mut Endpoint<Bulk, Dir>,
    buffer: Buffer,
    timeout: Duration,
    operation: &str,
) -> Result<Completion> {
    endpoint.submit(buffer);
    if let Some(completion) = endpoint.wait_next_complete(timeout) {
        completion
            .status
            .map_err(|error| map_transfer_error(operation, error))?;
        return Ok(completion);
    }

    // Cancellation is asynchronous. Consume the completion before reusing the endpoint.
    endpoint.cancel_all();
    while endpoint.pending() != 0 {
        let _ = endpoint.wait_next_complete(Duration::from_secs(1));
    }
    Err(timeout_error(operation))
}

fn invalid_length(operation: &str, length: usize) -> XcanError {
    XcanError::InvalidArgument(format!("unsupported {operation} length {length}"))
}

fn timeout_error(operation: impl Into<String>) -> XcanError {
    XcanError::Timeout {
        operation: operation.into(),
    }
}

fn permission_error(operation: &str) -> XcanError {
    let hint = if cfg!(target_os = "linux") {
        "install tools/60-xcan.rules, reload udev rules, and reconnect the device"
    } else {
        "check USB access permissions and the WinUSB driver on Windows"
    };
    XcanError::Permission {
        operation: operation.into(),
        hint: hint.into(),
    }
}

fn is_permission_denied(code: u32) -> bool {
    #[cfg(target_os = "macos")]
    {
        // IOKit kIOReturnNotPrivileged and kIOReturnNotPermitted.
        matches!(code, 0xe000_02c1 | 0xe000_02e2)
    }
    #[cfg(not(target_os = "macos"))]
    {
        i32::try_from(code).is_ok_and(|code| {
            io::Error::from_raw_os_error(code).kind() == io::ErrorKind::PermissionDenied
        })
    }
}

fn map_usb_error(operation: &str, error: nusb::Error) -> XcanError {
    match error.kind() {
        ErrorKind::Disconnected => XcanError::Disconnected {
            operation: operation.into(),
        },
        ErrorKind::PermissionDenied => permission_error(operation),
        _ if error.os_error().is_some_and(is_permission_denied) => permission_error(operation),
        _ => XcanError::Io(error.into()),
    }
}

fn map_transfer_error(operation: &str, error: TransferError) -> XcanError {
    match error {
        // nusb reports timed-out control transfers as Cancelled.
        TransferError::Cancelled => timeout_error(operation),
        TransferError::Stall => XcanError::Stall {
            operation: operation.into(),
        },
        TransferError::Disconnected => XcanError::Disconnected {
            operation: operation.into(),
        },
        TransferError::Unknown(code) if is_permission_denied(code) => permission_error(operation),
        _ => XcanError::Io(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_transfer_timeout_stall_and_disconnect() {
        let operation = "control IN";
        assert!(
            matches!(map_transfer_error(operation, TransferError::Cancelled), XcanError::Timeout { operation } if operation == "control IN")
        );
        assert!(
            matches!(map_transfer_error(operation, TransferError::Stall), XcanError::Stall { operation } if operation == "control IN")
        );
        assert!(
            matches!(map_transfer_error(operation, TransferError::Disconnected), XcanError::Disconnected { operation } if operation == "control IN")
        );
    }

    #[test]
    fn maps_other_transfer_errors_to_io() {
        assert!(
            matches!(map_transfer_error("bulk OUT", TransferError::Fault), XcanError::Io(error) if error.kind() == io::ErrorKind::Other)
        );
        assert!(
            matches!(map_transfer_error("bulk OUT", TransferError::InvalidArgument), XcanError::Io(error) if error.kind() == io::ErrorKind::InvalidInput)
        );
    }

    #[test]
    fn maps_platform_access_denied_with_a_hint() {
        #[cfg(target_os = "linux")]
        let (code, expected_hint) = (13, "tools/60-xcan.rules");
        #[cfg(target_os = "windows")]
        let (code, expected_hint) = (5, "WinUSB");
        #[cfg(target_os = "macos")]
        let (code, expected_hint) = (0xe000_02c1, "USB access permissions");
        assert!(
            matches!(map_transfer_error("bulk OUT", TransferError::Unknown(code)), XcanError::Permission { operation, hint } if operation == "bulk OUT" && hint.contains(expected_hint))
        );
    }
}
