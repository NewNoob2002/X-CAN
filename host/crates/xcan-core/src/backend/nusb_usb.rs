//! Pure-Rust `nusb` transport backend for X-CAN control, boot, and user-space `gs_usb`.

use std::io;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use nusb::transfer::{
    Buffer, Bulk, Completion, ControlIn, ControlOut, ControlType, EndpointDirection, In, Out,
    Recipient, TransferError,
};
use nusb::{DeviceInfo, Endpoint, ErrorKind, Interface, MaybeFuture};

use crate::backend::gs_usb_bus::GsUsbBus;
use crate::backend::jcan_bus::JcanBus;
use crate::error::{Result, XcanError};
use crate::transport::{BulkTransport, ControlTransport, DeviceDiscovery, jcan_ids, usb_ids};
use crate::types::{CanChannelConfig, DeviceDescriptor, DeviceMode};

/// A CAN channel driven directly over USB, without a kernel CAN driver.
pub type NusbCanBus = GsUsbBus<NusbControlTransport, NusbBulkTransport>;
/// A CAN channel on a JCAN adapter.
pub type NusbJcanBus = JcanBus<NusbBulkTransport>;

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
    if let Some(device) = first
        && matches.next().is_none()
    {
        return Ok(device);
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

    /// Open App interface 0 and start its CAN channel.
    ///
    /// On Linux `detach_kernel_driver` takes the interface from the kernel `gs_usb` driver, which
    /// removes its `can*` network interface until the bus is dropped.
    pub fn open_can(
        &self,
        serial: &str,
        detach_kernel_driver: bool,
        config: CanChannelConfig,
    ) -> Result<NusbCanBus> {
        let (control, bulk) = self.open_can_endpoints(serial, detach_kernel_driver)?;
        GsUsbBus::start(control, bulk, config)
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
        let bulk =
            NusbBulkTransport::open(&control.interface, usb_ids::EP_CAN_IN, usb_ids::EP_CAN_OUT)?;
        Ok((control, bulk))
    }

    fn enumerate_jcan() -> Result<impl Iterator<Item = (String, DeviceInfo)>> {
        let devices = nusb::list_devices()
            .wait()
            .map_err(|error| map_usb_error("enumerating JCAN devices", error))?;
        Ok(devices.filter_map(|info| {
            let matches = (info.vendor_id(), info.product_id()) == (jcan_ids::VID, jcan_ids::PID)
                && info.product_string() == Some(jcan_ids::PRODUCT);
            let serial = info.serial_number().filter(|_| matches)?.to_owned();
            Some((serial, info))
        }))
    }

    /// List the serial numbers of connected JCAN adapters.
    pub fn scan_jcan(&self) -> Result<Vec<String>> {
        Ok(Self::enumerate_jcan()?.map(|(serial, _)| serial).collect())
    }

    /// Open the JCAN adapter with this serial number and start its CAN channel.
    /// `termination` switches its built-in resistor.
    pub fn open_jcan(
        &self,
        serial: &str,
        config: CanChannelConfig,
        termination: bool,
    ) -> Result<NusbJcanBus> {
        Self::open_jcan_with_termination(serial, config, Some(termination))
    }

    pub(crate) fn open_jcan_with_termination(
        serial: &str,
        config: CanChannelConfig,
        termination: Option<bool>,
    ) -> Result<NusbJcanBus> {
        let (_, info) = Self::enumerate_jcan()?
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(serial))
            .ok_or_else(|| XcanError::NotFound(format!("JCAN serial {serial}")))?;
        let interface = info
            .open()
            .wait()
            .map_err(|error| map_usb_error("opening JCAN device", error))?
            .claim_interface(jcan_ids::INTERFACE)
            .wait()
            .map_err(|error| map_usb_error("claiming JCAN interface", error))?;
        let command = NusbBulkTransport::open(
            &interface,
            jcan_ids::EP_COMMAND_IN,
            jcan_ids::EP_COMMAND_OUT,
        )?;
        let events =
            NusbBulkTransport::open(&interface, jcan_ids::EP_EVENT_IN, jcan_ids::EP_EVENT_OUT)?;
        JcanBus::start_with_termination(command, events, config, termination)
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

/// Bulk transfers on one pair of endpoints.
pub struct NusbBulkTransport {
    ep_in: Mutex<Endpoint<Bulk, In>>,
    ep_out: Mutex<Endpoint<Bulk, Out>>,
}

impl NusbBulkTransport {
    fn open(interface: &Interface, ep_in: u8, ep_out: u8) -> Result<Self> {
        let ep_in = interface
            .endpoint(ep_in)
            .map_err(|error| map_usb_error("opening bulk IN endpoint", error))?;
        let ep_out = interface
            .endpoint(ep_out)
            .map_err(|error| map_usb_error("opening bulk OUT endpoint", error))?;
        Ok(Self {
            ep_in: Mutex::new(ep_in),
            ep_out: Mutex::new(ep_out),
        })
    }
}

impl Drop for NusbBulkTransport {
    /// A queued transfer keeps the interface claimed until it is reaped. If the process exits
    /// before that, nusb never gives the interface back to the kernel driver.
    fn drop(&mut self) {
        if let Ok(endpoint) = self.ep_in.get_mut() {
            endpoint.cancel_all();
            while endpoint.pending() != 0
                && endpoint
                    .wait_next_complete(Duration::from_secs(1))
                    .is_some()
            {}
        }
    }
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
        let received = receive(&mut *endpoint, requested, timeout, OPERATION)?;
        let payload = &received[..];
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
        transmit(&mut *endpoint, Buffer::from(data), timeout, OPERATION)
    }
}

/// The endpoint operations used by bulk transfers, so timeouts can be tested without hardware.
trait BulkQueue {
    fn pending(&self) -> usize;
    fn submit(&mut self, buffer: Buffer);
    fn wait_next_complete(&mut self, timeout: Duration) -> Option<Completion>;
    fn cancel_all(&mut self);
}

impl<Dir: EndpointDirection> BulkQueue for Endpoint<Bulk, Dir> {
    fn pending(&self) -> usize {
        Endpoint::pending(self)
    }

    fn submit(&mut self, buffer: Buffer) {
        Endpoint::submit(self, buffer);
    }

    fn wait_next_complete(&mut self, timeout: Duration) -> Option<Completion> {
        Endpoint::wait_next_complete(self, timeout)
    }

    fn cancel_all(&mut self) {
        Endpoint::cancel_all(self);
    }
}

/// Receive one transfer. On timeout it stays queued for the next call: cancelling it could
/// discard data that arrives at the same moment.
fn receive(
    queue: &mut impl BulkQueue,
    requested: usize,
    timeout: Duration,
    operation: &str,
) -> Result<Buffer> {
    // Queue only one transfer. With a hub behind a Type-C adapter (the suspected cause), 4 or
    // more made bulk OUT stall for milliseconds and cut loopback throughput from 4200 to 400
    // frames/s. On good links more transfers never gained much or lost fewer frames.
    if queue.pending() == 0 {
        queue.submit(Buffer::new(requested));
    }
    let completion = queue
        .wait_next_complete(timeout)
        .ok_or_else(|| timeout_error(operation))?;
    completion
        .into_result()
        .map_err(|error| map_transfer_error(operation, error))
}

/// Send one transfer. On timeout it is cancelled, and any bytes the device already accepted
/// are reported as sent, so the caller does not blindly resend them.
fn transmit(
    queue: &mut impl BulkQueue,
    buffer: Buffer,
    timeout: Duration,
    operation: &str,
) -> Result<usize> {
    queue.submit(buffer);
    if let Some(completion) = queue.wait_next_complete(timeout) {
        return completion
            .status
            .map(|()| completion.actual_len)
            .map_err(|error| map_transfer_error(operation, error));
    }

    // Cancellation is asynchronous. Consume the completion before reusing the endpoint.
    queue.cancel_all();
    let completion = loop {
        if let Some(completion) = queue.wait_next_complete(Duration::from_secs(1)) {
            break completion;
        }
    };
    match completion.status {
        Err(TransferError::Cancelled) if completion.actual_len > 0 => Ok(completion.actual_len),
        Err(error) => Err(map_transfer_error(operation, error)),
        Ok(()) => Ok(completion.actual_len),
    }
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

    /// Times out once, then yields `completion` for the same transfer.
    struct LateQueue {
        completion: Option<Completion>,
        pending: usize,
        submitted: usize,
        cancelled: bool,
        timed_out: bool,
    }

    impl LateQueue {
        fn new(
            data: &[u8],
            actual_len: usize,
            status: std::result::Result<(), TransferError>,
        ) -> Self {
            Self {
                completion: Some(Completion {
                    buffer: Buffer::from(data),
                    actual_len,
                    status,
                }),
                pending: 0,
                submitted: 0,
                cancelled: false,
                timed_out: false,
            }
        }
    }

    impl BulkQueue for LateQueue {
        fn pending(&self) -> usize {
            self.pending
        }

        fn submit(&mut self, _buffer: Buffer) {
            self.pending += 1;
            self.submitted += 1;
        }

        fn wait_next_complete(&mut self, _timeout: Duration) -> Option<Completion> {
            assert_ne!(self.pending, 0, "nusb panics when nothing is pending");
            if !std::mem::replace(&mut self.timed_out, true) {
                return None;
            }
            self.pending -= 1;
            self.completion.take()
        }

        fn cancel_all(&mut self) {
            self.cancelled = true;
        }
    }

    #[test]
    fn receive_timeout_keeps_the_transfer_for_the_next_call() {
        let mut queue = LateQueue::new(&[1, 2, 3], 3, Ok(()));
        let first = receive(&mut queue, 64, Duration::ZERO, "bulk IN");
        assert!(matches!(first, Err(XcanError::Timeout { .. })));
        assert!(!queue.cancelled);

        let second = receive(&mut queue, 64, Duration::ZERO, "bulk IN").unwrap();
        assert_eq!(&second[..], &[1, 2, 3]);
        assert_eq!((queue.submitted, queue.pending), (1, 0));
    }

    #[test]
    fn transmit_timeout_reports_bytes_already_sent() {
        let send = |actual_len, status| {
            let mut queue = LateQueue::new(&[0; 76], actual_len, status);
            let result = transmit(
                &mut queue,
                Buffer::from(vec![0; 76]),
                Duration::ZERO,
                "bulk OUT",
            );
            assert!(queue.cancelled);
            assert_eq!(queue.pending, 0);
            result
        };
        // Completed just before the cancellation took effect.
        assert_eq!(send(76, Ok(())).unwrap(), 76);
        assert_eq!(send(64, Err(TransferError::Cancelled)).unwrap(), 64);
        assert!(matches!(
            send(0, Err(TransferError::Cancelled)),
            Err(XcanError::Timeout { .. })
        ));
        assert!(matches!(
            send(0, Err(TransferError::Disconnected)),
            Err(XcanError::Disconnected { .. })
        ));
    }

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
