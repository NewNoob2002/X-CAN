//! Hardware transport backends (`nusb` cross-platform USB and Linux `SocketCAN`).

pub mod nusb_usb;

#[cfg(target_os = "linux")]
pub mod socketcan_bus;
