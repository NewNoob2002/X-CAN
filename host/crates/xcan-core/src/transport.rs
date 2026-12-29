//! USB constants and transport traits decoupling pure protocol logic from I/O.

use std::time::Duration;

use crate::error::{Result, XcanError};
use crate::types::{BusStatus, CanFrame, DeviceDescriptor, DeviceMode};

/// USB vendor/product IDs and interface/endpoint addresses matching `usb_descriptors.h`.
pub mod usb_ids {
    pub const VID: u16 = 0x1209;
    pub const APP_PID: u16 = 0x0001;
    pub const BOOT_PID: u16 = 0x0002;

    pub const INTERFACE_CAN: u8 = 0;
    pub const INTERFACE_CONTROL: u8 = 1;
    pub const INTERFACE_BOOT: u8 = 0;

    pub const EP_CAN_IN: u8 = 0x81;
    pub const EP_CAN_OUT: u8 = 0x02;
}

/// USB identity of the JCAN (JTool-CAN) adapter. The vendor ID is not a registered one, so the
/// product name must match too.
pub mod jcan_ids {
    pub const VID: u16 = 0xffff;
    pub const PID: u16 = 0x0004;
    pub const PRODUCT: &str = "JTool-CAN";

    pub const INTERFACE: u8 = 0;
    pub const EP_COMMAND_IN: u8 = 0x82;
    pub const EP_COMMAND_OUT: u8 = 0x02;
    pub const EP_EVENT_IN: u8 = 0x83;
    pub const EP_EVENT_OUT: u8 = 0x03;
}

/// Vendor-interface EP0 control transfer abstraction (implemented by `nusb` and test fakes).
pub trait ControlTransport: Send {
    fn mode(&self) -> DeviceMode;
    fn serial(&self) -> &str;

    fn control_in(
        &self,
        interface: u8,
        request: u8,
        value: u16,
        length: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>>;

    fn control_out(
        &self,
        interface: u8,
        request: u8,
        value: u16,
        data: &[u8],
        timeout: Duration,
    ) -> Result<()>;
}

/// Bulk endpoint transport for user-space `gs_usb` CAN data transfers.
pub trait BulkTransport: Send {
    /// Receive one transfer. After a timeout the request stays queued, so data arriving later is
    /// returned by the next call; keep `buf` large enough for any frame on every call.
    fn bulk_in(&self, buf: &mut [u8], timeout: Duration) -> Result<usize>;
    /// Send one transfer and return the bytes sent, which can be fewer than `data.len()` when the
    /// timeout interrupts it. On a timeout error no bytes were reported sent.
    fn bulk_out(&self, data: &[u8], timeout: Duration) -> Result<usize>;
}

/// Device discovery and connection factory (implemented by `nusb` and test fakes).
pub trait DeviceDiscovery: Send + Sync {
    fn scan(&self, modes: &[DeviceMode]) -> Result<Vec<DeviceDescriptor>>;
    fn open_control(&self, serial: &str, mode: DeviceMode) -> Result<Box<dyn ControlTransport>>;
}

/// Unified CAN data bus interface implemented by both `nusb` (`gs_usb`) and Linux `SocketCAN`.
pub trait CanBus: Send {
    fn send(&mut self, frame: &CanFrame) -> Result<()>;
    fn recv(&mut self, timeout: Duration) -> Result<Option<CanFrame>>;
    fn stop(&mut self) -> Result<()>;

    /// Submit a frame without waiting for queue space. `Ok(false)` means nothing was submitted
    /// and the caller can retry after servicing receive. The default preserves legacy buses.
    fn try_send(&mut self, frame: &CanFrame) -> Result<bool> {
        self.send(frame).map(|()| true)
    }

    /// Whether TX echoes are inferred from a count instead of identified by the device.
    fn counted_tx_echoes(&self) -> bool {
        false
    }

    fn restart(&mut self) -> Result<()> {
        Err(XcanError::Unsupported("CAN restart".into()))
    }

    fn status(&mut self) -> Result<BusStatus> {
        Ok(BusStatus::default())
    }

    /// Cumulative number of frames lost to software receive queues.
    fn receive_drops(&self) -> u64 {
        0
    }

    /// Check whether this backend can distinguish transmission from mere submission.
    fn require_tx_confirmation(&mut self) -> Result<()> {
        Ok(())
    }
}
